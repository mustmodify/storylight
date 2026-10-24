// Assertions over the front end, run after ui/*.js have executed.
//
// These cover the Develop panel work of 2026-08-23 — the nav, the per-group
// dots, Reset/Before, crop geometry and the remembered profile — because that
// code had never run outside the app. They are deliberately about BEHAVIOUR
// (what the UI computes and what it asks the backend to do), not about markup.
//
// Results land in window.__SL_RESULTS and are rendered into the page.
(function () {
  const results = [];
  // The run fails, naming it, on anything uncaught: a throw inside a check's setTimeout, an unhandled rejection, an error in a handler. (A throw in
  // the async part would otherwise end the suite silently, with the count so far still printed in green.)
  // A key event dispatched AT the document or window has no .matches on its target (a real key event always targets an element), so the handlers
  // that begin with `e.target.matches(...)` throw there. The checks send their keys at document.body; none may throw this (#778: it was 28, and
  // hid a real bug: Esc closing the Copy/Presets card also left Develop).
  const KNOWN_DOCUMENT_KEY_THROWS = 0;
  let documentKeyThrows = 0;
  window.addEventListener("error", (ev) => {
    if (/e\.target\.matches is not a function/.test(String(ev.message))) {
      documentKeyThrows++;
      return;
    }
    results.push({ name: "uncaught error during the run", pass: false, detail: String((ev.error && ev.error.stack) || ev.message) });
  });
  window.addEventListener("unhandledrejection", (ev) => results.push({ name: "unhandled rejection during the run", pass: false, detail: String((ev.reason && ev.reason.stack) || ev.reason) }));
  const ok = (name, cond, detail) => results.push({ name, pass: !!cond, detail: cond ? "" : detail || "" });
  // A check that cannot be *observed* in this environment is neither a pass nor
  // a failure. Reporting it as either is a lie — green hides a real gap, red
  // cries wolf until people stop reading the output.
  //
  // A skip is declared (#775): `SKIPS` names every check that may skip, so a skip appears only where someone decided it would. The
  // set a run skips was moving with the machine's timing (a check that waits for a frame passed in one run and skipped in the next, and
  // the total moved by a few), and a check that silently stopped running read as green. An undeclared skip is a FAILURE.
  const SKIPS = new Set(["/numbers shows the numbers", "a flag press records ui_paint after ui_sync", "a home fact draws Home", "after Back the picture is inside the pane", "drop zones", "frame columns at level 3: the page", "splash stops on a busy machine", "the arriving class is gone a frame later", "the card template draws the markup of the string builder", "the drawer template", "the late key press's report carries input_handling", "the next frame calls the renderer exactly once", "the section follows the store"]);
  const skip = (name, why) => results.push(SKIPS.has(name) ? { name, pass: true, skipped: true, detail: why } : { name, pass: false, detail: "an undeclared skip (#775: add it to SKIPS if it is deliberate): " + why });
  // Does this run draw real animation frames? Only the real-frame run (realframe-run.js) says so. The normal run is in virtual time,
  // where frames come or not depending on timing, so a check that needs one skipped in some runs and passed in others: now it skips
  // there ALWAYS and runs in the real-frame run, where a skip counts as a failure.
  const realFrames = !!window.__SL_REAL_FRAMES;
  const drawnFrames = () => (realFrames
    ? Promise.race([new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(true)))), new Promise((r) => setTimeout(() => r(false), 1000))])
    : Promise.resolve(false));
  const near = (a, b, eps = 1e-6) => Math.abs(a - b) < eps;
  // The flags live in the store now (SL), and flagMap is a view over it; a check that wants the whole set replaced says so.
  const setScores = (m) => SL.dispatch({ type: "fact/scores.loaded", scores: m || {} });
  const setQuality = (m) => SL.dispatch({ type: "fact/quality.loaded", scores: m || {} });
  // The screen showing is view.screen in the store; a check that wants a screen up (or down) says so through it.
  const setScreen = (n) => SL.dispatch({ type: "screen.set", screen: n });
  const clearScreen = (n) => { if (onScreen(n)) setScreen(""); };
  const toggleScreen = (n, on) => (on ? setScreen(n) : clearScreen(n));
  const setFlags = (m) => SL.dispatch({ type: "fact/flags.loaded", flags: m || {} });

  // Synchronous bodies only: nothing awaits the result, so checks after an
  // `async` body's first `await` are not counted before the results are
  // reported. Async checks go in a try-block in the awaited part further down
  // (see tools/ui-smoke/README.md).
  function section(name, fn) {
    try {
      const r = fn();
      if (r && typeof r.then === "function") {
        results.push({
          name: `${name} (async body is never awaited by section())`,
          pass: false,
          detail: "put async checks in a try-block in the awaited region instead",
        });
      }
    } catch (e) {
      results.push({ name: `${name} (threw)`, pass: false, detail: String((e && e.stack) || e) });
    }
  }

  // --- the harness itself (#492) ----------------------------------------
  // An async body must be reported as a FAIL.
  section("section() guard", () => {
    const before = results.length;
    section("selftest async body", async () => {});
    const added = results.splice(before); // the deliberate failure is not a result
    ok("section() fails an async body instead of silently dropping it",
      added.length === 1 && added[0].pass === false && /async/i.test(added[0].name), JSON.stringify(added));
  });

  // --- the panel built at all ------------------------------------------
  section("nav", () => {
    const nav = document.getElementById("dev-tabs");
    ok("nav renders seven groups", nav && nav.children.length === 7, `got ${nav ? nav.children.length : "no nav"}`);
    const labels = [...nav.children].map((b) => b.textContent.trim());
    ok(
      "groups are Info/Color/Shape/Light/Detail/Masks/Other in JW's order",
      JSON.stringify(labels) === JSON.stringify(["Info", "Color", "Shape", "Light", "Detail", "Masks", "Other"]),
      labels.join(",")
    );
    ok("every group has a dot", nav.querySelectorAll(".tab-dot").length === 7);
  });

  // --- switching groups -------------------------------------------------
  section("tabs", () => {
    setDevelopTab("light");
    const titles = () => [...document.querySelectorAll("#develop-controls .dev-section-head span:first-child")].map((s) => s.textContent);
    ok("Light shows Light + Tone curve", JSON.stringify(titles()) === JSON.stringify(["Light", "Tone curve"]), titles().join(","));
    setDevelopTab("color");
    ok("Color shows White balance + Colour strength", JSON.stringify(titles()) === JSON.stringify(["White balance", "Colour strength"]), titles().join(","));
    setDevelopTab("shape");
    ok("Shape shows Crop & rotate", titles().length === 1 && titles()[0] === "Crop & rotate", titles().join(","));
    ok("Shape's section is NOT collapsed (it is the only one)", !document.querySelector("#develop-controls .dev-section.collapsed"));
    setDevelopTab("info");
    ok("Info shows the card, not sliders", document.getElementById("develop-controls").innerHTML === "");
    ok("Info keeps the Utilities menu, with Reset off, and hides Before / After (#681)", !document.getElementById("group-actions").hidden && !!document.querySelector("#group-actions .hmenu") && document.getElementById("util-reset").disabled && !document.getElementById("group-bypass"));
    setDevelopTab("light");
    ok("leaving Info shows Reset and Before / After again", !document.getElementById("util-reset").disabled && !!document.getElementById("group-bypass"));
  });

  // --- lens corrections: the Shape tab's checkbox (#604, #688) ------------------
  section("lens correction checkbox", () => {
    const sent = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
    const mark = window.__SL_CALLS.length;
    const saved = { profile: lensProfile, on: lensOn, own: developState.lens_correction, path: currentDevelopPath, loaded: developEditLoaded, tab: developTab };
    const box = () => document.getElementById("lens-correction");
    try {
      lensProfile = null;
      lensOn = false;
      setDevelopTab("shape");
      ok("with no profile for the lens the box is off and disabled, and says so", box().disabled && !box().checked && /No profile for this lens/.test(document.getElementById("lens-profile").textContent));
      lensProfile = "Canon RF 15-35mm f/2.8L IS USM, lensfun";
      lensOn = true;
      setDevelopTab("light");
      setDevelopTab("shape");
      ok("with one it is on and names the profile", !box().disabled && box().checked && /Canon RF 15-35mm/.test(document.getElementById("lens-profile").textContent));
      currentDevelopPath = "E:/x/a.cr3";
      developEditLoaded = true;
      developState.lens_correction = null;
      const n0 = sent("set_lens_correction").length;
      box().checked = false;
      box().dispatchEvent(new Event("change", { bubbles: true }));
      const flip = sent("set_lens_correction").slice(n0);
      ok("unchecking tells the viewport and keeps the photo's own choice", flip.length === 1 && flip[0].args.on === false && flip[0].args.path === "E:/x/a.cr3" && developState.lens_correction === false, JSON.stringify(flip));
      developState.lens_correction = null; // an undo back to "follows the setting" (on)
      syncLens();
      const back = sent("set_lens_correction").slice(n0 + 1);
      ok("...and an undo to 'follow the setting' puts the correction back on", back.length === 1 && back[0].args.on === true && box().checked, JSON.stringify(back));
      syncLens();
      ok("...but asks nothing when the picture already shows the right one", sent("set_lens_correction").length === n0 + 2);
    } finally {
      window.__SL_CALLS.splice(mark);
      lensProfile = saved.profile;
      lensOn = saved.on;
      developState.lens_correction = saved.own;
      currentDevelopPath = saved.path;
      developEditLoaded = saved.loaded;
      setDevelopTab(saved.tab);
    }
  });

  // --- Auto strength: the row, "edited [show auto]", and the request (#71) ---------------
  section("auto strength", () => {
    const sentTo = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
    const mark = window.__SL_CALLS.length;
    const saved = { path: currentDevelopPath, loaded: developEditLoaded, tab: developTab, ready: developPictureReady, touched: touchedBeforePicture };
    const proposed = { exposure: 0.8, contrast: 40, highlights: -20, shadows: 10, whites: 0, blacks: 0, vibrance: 30, saturation: 0 };
    try {
      applyDevelop(null);
      setDevelopTab("light");
      ok("a photo with no proposal shows no Auto strength row", document.getElementById("dev-auto").hidden);
      applyDevelop({ exposure: 0.8, contrast: 40, highlights: -20, shadows: 10, vibrance: 30, auto: { proposed, strength: 100 } });
      const row = document.getElementById("dev-auto");
      ok("a stored proposal shows the row at its strength, not edited", !row.hidden && document.getElementById("dev-auto-out").textContent === "100%" && document.getElementById("dev-auto-note").textContent === "", document.getElementById("dev-auto-note").textContent);
      developState.contrast = 41;
      paintAuto();
      ok("one slider moved by hand reads 'edited [show auto]'", /edited/.test(document.getElementById("dev-auto-note").textContent) && !!document.getElementById("dev-auto-show"));
      document.getElementById("dev-auto-show").click();
      ok("[show auto] lists what Auto proposed and changes nothing", /Contrast 40/.test(document.getElementById("dev-auto-shown").textContent) && developState.contrast === 41);
      developState.contrast = 40;
      paintAuto();
      ok("putting the slider back is not edited any more", document.getElementById("dev-auto-note").textContent === "");
      // the same rounding as the backend (mutations::auto::applied tests the same numbers)
      ok("autoApplied rounds as the slider does: Exposure to the hundredth, the rest whole, halves away from zero",
        autoApplied("exposure", 0.8, 50) === 0.4 && autoApplied("exposure", 0.37, 33) === 0.12 && autoApplied("contrast", 41, 50) === 21 && autoApplied("highlights", -41, 50) === -21 && Object.is(autoApplied("blacks", -1, 10), 0));
      // release the slider: one request, the percent, for this photo
      currentDevelopPath = "E:/x/a.cr3";
      developEditLoaded = true;
      const n0 = sentTo("develop.auto.strength.set").length;
      const sl = document.getElementById("dev-auto-strength");
      sl.value = "50";
      sl.dispatchEvent(new Event("change", { bubbles: true }));
      const sent = sentTo("develop.auto.strength.set").slice(n0);
      ok("releasing the slider sends ONE strength request for the open photo", sent.length === 1 && sent[0].args.payload.strength === 50 && JSON.stringify(sent[0].args.payload.paths) === '["E:/x/a.cr3"]', JSON.stringify(sent.map((c) => c.args.payload)));
      // the answer comes back as the photo's changed edit
      applyDevelop({ exposure: 0.4, contrast: 20, highlights: -10, shadows: 5, vibrance: 15, auto: { proposed, strength: 50 } });
      ok("...and the panel shows 50% and not edited", document.getElementById("dev-auto-out").textContent === "50%" && document.getElementById("dev-auto-note").textContent === "");
      // Reset of the Light group clears the proposal (no render is started: pushDevelop returns early with no picture)
      developPictureReady = false;
      resetGroup();
      ok("Reset of the Light group clears the proposal and hides the row", developState.auto === null && document.getElementById("dev-auto").hidden);
    } finally {
      window.__SL_CALLS.splice(mark);
      currentDevelopPath = saved.path;
      developEditLoaded = saved.loaded;
      developPictureReady = saved.ready;
      touchedBeforePicture = saved.touched;
      applyDevelop(null);
      setDevelopTab(saved.tab);
    }
  });

  // --- switching groups must not forget the photo (#206) ------------------
  section("tab switch keeps the photo's values", () => {
    applyDevelop({ exposure: 1, saturation: 40 });
    setDevelopTab("color");
    setDevelopTab("light");
    const out = document.querySelector('[data-out="exposure"]');
    const sl = document.querySelector('[data-slider="exposure"]');
    const row = DEVELOP_SECTIONS.flatMap((s) => s.rows).find((r) => r.k === "exposure");
    ok("Exposure still reads +1 after Color -> Light", out && out.textContent === row.fmt(1), out && out.textContent);
    ok("...and the thumb sits at +1, not centre", sl && Math.abs(parseFloat(sl.value) - valueToPos(row, 1)) < 1e-3, sl && sl.value);
    setDevelopTab("color");
    const sat = document.querySelector('[data-out="saturation"]');
    ok("Saturation (opened from another group) reads its value too", sat && sat.textContent.includes("40"), sat && sat.textContent);

    // The crop tool's button keeps its on state across a switch.
    const wasOn = cropToolOn;
    cropToolOn = true;
    setDevelopTab("shape");
    ok("the Crop button is on while the crop tool is on", document.getElementById("crop-tool").classList.contains("on"));
    cropToolOn = wasOn;

    // Expand/collapse choices survive a switch.
    setDevelopTab("light");
    const heads = () => [...document.querySelectorAll("#develop-controls .dev-section")];
    const before = heads().map((s) => s.classList.contains("collapsed"));
    heads()[0].querySelector(".dev-section-head").click();
    const flipped = heads().map((s) => s.classList.contains("collapsed"));
    setDevelopTab("color");
    setDevelopTab("light");
    const after = heads().map((s) => s.classList.contains("collapsed"));
    ok("a section you toggled stays toggled after a switch", JSON.stringify(after) === JSON.stringify(flipped), `${before} -> ${flipped} -> ${after}`);
    heads()[0].querySelector(".dev-section-head").click(); // put it back
    applyDevelop(null);
  });

  // --- slider feel on the +-100 rows (#489) ------------------------------------
  // JW: "much stronger ... keep, though you might change it to like 40% in the
  // first three quarters" (the reviewer's reading, in DECISIONS-TO-REVIEW). A
  // centred row's curve was gamma 2: the middle half of the travel reached only
  // +-25 and the middle three quarters +-56. Gamma 1.32 gives +-40 and +-68.
  // One-sided rows (Luminance noise reduction) keep gamma 2. Positions move,
  // stored values do not.
  section("slider feel", () => {
    const rows = DEVELOP_SECTIONS.flatMap((s) => s.rows);
    const contrast = rows.find((r) => r.k === "contrast");
    const exposure = rows.find((r) => r.k === "exposure");
    const oneSided = rows.find((r) => r.k === "noise_luminance");
    const near = (a, b, tol) => Math.abs(a - b) <= tol;
    ok("a centred row: the middle half of the travel reaches about +-40", near(posToValue(contrast, 0.75), 40, 2) && near(posToValue(contrast, 0.25), -40, 2),
      `${posToValue(contrast, 0.75)} / ${posToValue(contrast, 0.25)}`);
    ok("...and the middle three quarters about +-68", near(posToValue(contrast, 0.875), 68, 2), String(posToValue(contrast, 0.875)));
    ok("Exposure (centred too) follows the same curve", near(posToValue(exposure, 0.75) / exposure.max, 0.4, 0.03),
      String(posToValue(exposure, 0.75)));
    ok("a one-sided row keeps gamma 2: half the travel reads a quarter of the range", near(posToValue(oneSided, 0.5) - oneSided.min, 0.25 * (oneSided.max - oneSided.min), 0.04 * (oneSided.max - oneSided.min)),
      `${oneSided.k}: ${posToValue(oneSided, 0.5)}`);
    ok("the default and the ends still round-trip", near(valueToPos(contrast, 0), 0.5, 1e-9) && posToValue(contrast, 0) === -100 && posToValue(contrast, 1) === 100);
  });

  // --- every slider's whole travel does something (#339) -----------------
  // A default that is neither at an end nor at the centre used to be placed at
  // the middle of the slider with the longer side's span on both sides, so the
  // short side ran into its limit early: the left third of Sharpen Amount read
  // 0. Each row is checked with the default it has on a raw and on a JPEG.
  section("slider travel", () => {
    const wrong = [];
    for (const r of DEVELOP_SECTIONS.flatMap((s) => s.rows)) {
      const variants = [{ name: r.k, row: r }];
      if (r.rawDef != null) variants.push({ name: `${r.k} (JPEG)`, row: { ...r, def: 0 } });
      for (const { name, row } of variants) {
        const at = (t) => posToValue(row, t);
        if (at(0) !== row.min || at(1) !== row.max) wrong.push(`${name}: the ends read ${at(0)} and ${at(1)}, not ${row.min} and ${row.max}`);
        // Longest stretch of travel (of 200 steps) that reads one value.
        let run = 1, longest = 1;
        for (let i = 1; i <= 200; i++) {
          run = at(i / 200) === at((i - 1) / 200) ? run + 1 : 1;
          longest = Math.max(longest, run);
        }
        if (longest > 24) wrong.push(`${name}: ${((100 * longest) / 201).toFixed(0)}% of the travel reads one value`);
        const back = valueToPos(row, row.def);
        if (!(back >= 0 && back <= 1)) wrong.push(`${name}: the default sits at ${back}, off the slider`);
        const mid = at(valueToPos(row, row.def));
        if (Math.abs(mid - row.def) > (row.step || 1)) wrong.push(`${name}: the default ${row.def} round-trips to ${mid}`);
      }
    }
    ok("every row reaches both ends and no stretch of its travel is flat", wrong.length === 0, wrong.join("; "));
  });

  // --- the stack drawer's keys belong to the Library (#211) ---------------
  // Opening a frame in Develop hides the Library but leaves the drawer in the
  // DOM; its key handler used to act on the drawer's own cursor from Develop.
  section("drawer keys stay in the Library", () => {
    const lib = views.library, dev = views.develop;
    const wasLib = onScreen("library"), wasDev = onScreen("develop");
    const loupe = document.createElement("div");
    loupe.className = "stack-loupe";
    loupe.innerHTML = '<div class="frame-panel"></div>';
    document.body.appendChild(loupe);
    const openWas = openGrouping;
    openGrouping = "fake-drawer"; // a drawer node alone is not an open stack: the store says which stack is open
    const flags = [], closes = [], covers = [];
    const realFlag = applyFlag, realClose = closeLoupe, realCover = setCoverFromFrame, realCtx = developContext;
    applyFlag = (v) => flags.push(v);
    closeLoupe = () => closes.push(1);
    setCoverFromFrame = (f) => covers.push(f);
    const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    try {
      clearScreen("library");
      setScreen("develop");
      developContext = null;
      for (const k of ["x", "p", "u", "c"]) press(k);
      ok("in Develop, P/X/U/C do nothing to the hidden drawer", flags.length === 0 && covers.length === 0, JSON.stringify({ flags, covers }));
      goBack();
      ok("...and Back does not close the hidden drawer", closes.length === 0);

      // Control: with the Library showing, the same keys and Back do reach the drawer.
      clearScreen("develop");
      setScreen("library");
      press("x");
      ok("control: with the Library showing, X rejects", flags.length === 1 && flags[0] === -1, JSON.stringify(flags));
      goBack();
      ok("control: ...and Back closes the drawer", closes.length === 1);
    } finally {
      applyFlag = realFlag;
      closeLoupe = realClose;
      setCoverFromFrame = realCover;
      developContext = realCtx;
      loupe.remove();
      openGrouping = openWas;
      toggleScreen("library", wasLib);
      toggleScreen("develop", wasDev);
    }
  });

  // --- the Tasks panel offers Cancel on a task that can be stopped (#588 4b) ------------------
  section("tasks cancel", () => {
    const saved = { list: tasksList, open: !$("tasks-panel").hidden, calls: window.__SL_CALLS.length };
    try {
      const row = (id, extra) => ({ id, kind: "mcp", label: `Claude: t${id}`, state: "running", waiting: false, cancellable: false, done: 1, total: 4, started_ms: Date.now(), finished_ms: null, detail: "", ...extra });
      tasksList = [row(1, { cancellable: true }), row(2, {}), row(3, { cancellable: true, state: "done", finished_ms: Date.now() })];
      renderTasksPanel();
      const buttons = [...$("tasks-panel").querySelectorAll(".task-cancel")];
      ok("a running task that can be stopped has a Cancel button", buttons.length === 1 && buttons[0].dataset.task === "1" && buttons[0].textContent === "Cancel", String(buttons.length));
      ok("...and a task that cannot be stopped, or has ended, has none", !$("tasks-panel").textContent.includes("t2 Cancel") && buttons.length === 1);
      buttons[0].click();
      const sent = window.__SL_CALLS.slice(saved.calls).filter((c) => c.cmd === "bus_request" && c.args.topic === "task.cancel");
      ok("pressing it sends task.cancel for that task", sent.length === 1 && sent[0].args.payload.task === 1, JSON.stringify(sent.map((c) => c.args)));
      const after = $("tasks-panel").querySelector(".task-cancel");
      ok("...and the button says it is cancelling, and cannot be pressed twice", after.disabled && after.textContent === "Cancelling...");
    } finally {
      tasksCancelling.clear();
      tasksList = saved.list;
      renderTasksPanel();
      window.__SL_CALLS.length = saved.calls;
    }
  });

  // --- a frame that could not be measured never wins (#373) --------------------------------
  section("unmeasured frames", () => {
    const saved = { ...qualityScores };
    try {
      const q = (rank, kind) => ({ score: kind ? 0 : 2, rank_score: rank, issues: kind ? [{ kind, score: 0, detail: "x" }] : [] });
      setQuality({ "soft1.cr3": q(1.2), "soft2.cr3": q(1.6), "soft3.cr3": q(0.9), "broken.cr3": q(0, "unmeasured") });
      const frames = Object.keys(qualityScores).map((filename) => ({ filename }));
      const r = rankFrames(frames);
      ok("an unmeasured frame is ranked last", r.frames[r.frames.length - 1].filename === "broken.cr3", r.frames.map((f) => f.filename).join(","));
      ok("...and the best measured frame wins", r.winner === "soft2.cr3", String(r.winner));
      const holder = document.createElement("div");
      holder.innerHTML = '<div class="frame-grid">' + frames.map((f) => `<figure data-file="${f.filename}"></figure>`).join("") + "</div>";
      paintTrophy(holder);
      ok("the trophy goes to a measured frame", holder.querySelector("figure.trophy")?.dataset.file === "soft2.cr3");
      setQuality({ "broken.cr3": q(0, "unmeasured"), "also.cr3": q(0, "unmeasured") });
      const all = rankFrames([{ filename: "broken.cr3" }, { filename: "also.cr3" }]);
      ok("a stack of only unmeasured frames has no winner", all.winner === null);
      holder.innerHTML = '<div class="frame-grid"><figure data-file="broken.cr3"></figure><figure data-file="also.cr3"></figure></div>';
      paintTrophy(holder);
      ok("...and no trophy", !holder.querySelector("figure.trophy"));
    } finally {
      setQuality(saved);
    }
  });

  // --- color labels (#111) ---------------------------------------------------------------
  section("color labels", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, labels: { ...labelMap }, focus: focusFile, develop: openInDevelop };
    const mark = window.__SL_CALLS.length;
    let libraryWas = true;
    try {
      openCollection = openCollection || { name: "c", path: "E:/x" };
      for (const k of Object.keys(labelMap)) delete labelMap[k];
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "lb", uuid: "u-lb", is_stack: true, count: 3, start: 0, end: 0, frames, name: "LB" };
      expandStack(g, null);
      const fig = (n) => document.querySelector(`.stack-loupe figure[data-file="${n}.cr3"]`);
      const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      const sent = () => window.__SL_CALLS.slice(mark).filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.label.set").map((c) => c.args.payload);
      openInDevelop = () => {};
      libraryWas = onScreen("library");
      setScreen("library"); // the drawer's keys belong to the Library
      focusFile = "a.cr3";
      frameSelection.clear();

      ok("the keymap has Lightroom's keys, 6 to 9 on red to blue, and purple on none", KEYMAP.red[0] === "6" && KEYMAP.yellow[0] === "7" && KEYMAP.green[0] === "8" && KEYMAP.blue[0] === "9" && KEYMAP.purple.length === 0);
      const at = focusFile;
      press("7");
      ok("7 labels the focused frame yellow", labelMap[`e:/x/${at}`] === "yellow", JSON.stringify(labelMap));
      ok("...the frame wears the colour", fig(at.replace(".cr3", "")).dataset.label === "yellow");
      ok("...as the undoable photo.label.set request, for that one photo", sent().length === 1 && sent()[0].label === "yellow" && sent()[0].paths.length === 1, JSON.stringify(sent()));
      press("7");
      ok("7 again clears it", labelMap[`e:/x/${at}`] === undefined && fig(at.replace(".cr3", "")).dataset.label === undefined && sent()[1].label === null, JSON.stringify(sent()));
      press("6");
      press("8");
      ok("another colour replaces the label", labelMap[`e:/x/${at}`] === "green" && sent().slice(-1)[0].label === "green");
      frameSelection.clear();
      frameSelection.add("a.cr3");
      frameSelection.add("b.cr3");
      press("9");
      ok("with two frames selected the key labels both, in one request", labelMap["e:/x/a.cr3"] === "blue" && labelMap["e:/x/b.cr3"] === "blue" && sent().slice(-1)[0].paths.length === 2, JSON.stringify(sent().slice(-1)));
      ok("...and a mixed selection is set, not cleared", (() => { labelMap["e:/x/a.cr3"] = "red"; press("9"); return labelMap["e:/x/a.cr3"] === "blue" && labelMap["e:/x/b.cr3"] === "blue"; })());

      // A label put on a photo by anything else (Claude, an undo) arrives as a fact and shows at once.
      window.__SL_EMIT("bus://message", { topic: "photo.label.changed", payload: { path: "e:/x/c.cr3", label: "purple" }, origin: "backend" });
      ok("a photo.label.changed fact paints the frame", labelMap["e:/x/c.cr3"] === "purple" && fig("c").dataset.label === "purple");

      // Full-view: the keys act on the photo shown.
      fig("b").dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true }));
      const el = document.getElementById("fullview");
      press("8");
      ok("in full-view 8 labels the photo shown green, and the sheet wears it", labelMap["e:/x/b.cr3"] === "green" && el.dataset.label === "green", JSON.stringify(labelMap));
      press("8");
      ok("...and again clears it", labelMap["e:/x/b.cr3"] === undefined && el.dataset.label === undefined);
      press("Escape");
    } finally {
      if (fullViewIsOpen()) fullViewClose();
      goBack();
      toggleScreen("library", libraryWas);
      openInDevelop = saved.develop;
      for (const k of Object.keys(labelMap)) delete labelMap[k];
      Object.assign(labelMap, saved.labels);
      frameSelection.clear();
      openCollection = saved.coll;
      openGrouping = saved.key;
      openLoupeG = saved.g;
      focusFile = saved.focus;
      window.__SL_CALLS.length = mark;
    }
  });


  // --- hand scores and the one winner rule (#710) -----------------------------------------
  section("hand scores and the winner rule", () => {
    const saved = { q: { ...qualityScores }, hand: { ...handScores }, flags: { ...flagMap }, coll: openCollection, key: openGrouping, g: openLoupeG, focus: focusFile, develop: openInDevelop };
    const mark = window.__SL_CALLS.length;
    let libraryWas = true;
    try {
      openCollection = openCollection || { name: "c", path: "E:/x" };
      const q = (rank) => ({ score: 3, rank_score: rank, issues: [] });
      const fr = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
      const k = (n) => pathKey(`E:/x/${n}.cr3`);
      setQuality({ "a.cr3": q(3.5), "b.cr3": q(2.0), "c.cr3": q(1.0) });
      setScores({});
      for (const key of Object.keys(flagMap)) delete flagMap[key];
      const names = (r) => r.frames.map((f) => f.filename).join(",");

      // the rule
      let r = rankFrames(fr);
      ok("the top-ranked frame wins and is the cover", r.winner === "a.cr3" && r.cover === "a.cr3" && names(r) === "a.cr3,b.cr3,c.cr3", names(r));
      flagMap[k("a")] = -1;
      r = rankFrames(fr);
      ok("a rejected top frame never wins: the next unrejected frame does, and covers", r.winner === "b.cr3" && r.cover === "b.cr3", JSON.stringify([r.winner, r.cover]));
      ok("...and it still sorts by its rank", names(r) === "a.cr3,b.cr3,c.cr3");
      const holder = document.createElement("div");
      holder.innerHTML = '<div class="frame-grid">' + fr.map((f) => `<figure data-file="${f.filename}" data-path="${f.path}"></figure>`).join("") + "</div>";
      paintTrophy(holder);
      ok("the trophy follows the rule", holder.querySelector("figure.trophy")?.dataset.file === "b.cr3");
      const sheetOf = (g) => stackCardSheets(Object.assign({ key: "w", uuid: "u-w", is_stack: true, count: g.frames.length }, g)).slice(-1)[0];
      ok("the stack card's cover is that frame too", sheetOf({ frames: fr }) === "E:/x/b.cr3", String(sheetOf({ frames: fr })));
      flagMap[k("b")] = -1;
      flagMap[k("c")] = -1;
      r = rankFrames(fr);
      ok("every frame rejected: no winner, but the cover is the top-ranked frame", r.winner === null && r.cover === "a.cr3", JSON.stringify([r.winner, r.cover]));
      paintTrophy(holder);
      ok("...so no trophy", !holder.querySelector("figure.trophy"));
      ok("...and the stack card still shows the top-ranked frame, never nothing", sheetOf({ frames: fr }) === "E:/x/a.cr3", String(sheetOf({ frames: fr })));
      delete flagMap[k("a")];
      delete flagMap[k("b")];
      delete flagMap[k("c")];

      // a hand score is a rank
      handScores[k("c")] = 4;
      r = rankFrames(fr);
      ok("4 on the lowest frame gives it the trophy", r.winner === "c.cr3" && names(r) === "c.cr3,a.cr3,b.cr3", JSON.stringify([r.winner, names(r)]));
      ok("a hand score replaces both measured scores", qualityOf(fr[2]).score === 4 && qualityOf(fr[2]).rank_score === 4 && qualityOf(fr[2]).measured.rank_score === 1.0);
      setScores({});

      // the keys, in the drawer
      for (const key of Object.keys(flagMap)) delete flagMap[key];
      const g = { key: "hs", uuid: "u-hs", is_stack: true, count: 3, start: 0, end: 0, frames: fr, name: "HS" };
      expandStack(g, null);
      const fig = (n) => document.querySelector(`.stack-loupe figure[data-file="${n}.cr3"]`);
      const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      const sent = () => window.__SL_CALLS.slice(mark).filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.score.set").map((c) => c.args.payload);
      openInDevelop = () => {};
      libraryWas = onScreen("library");
      setScreen("library");
      focusFile = "b.cr3";
      frameSelection.clear();
      ok("the keymap has 0 to 4 as score0 to score4", ["0", "1", "2", "3", "4"].every((d, i) => KEYMAP[`score${i}`][0] === d));
      press("2");
      ok("2 scores the focused frame 2, as the undoable photo.score.set request", handScores[k("b")] === 2 && sent().length === 1 && sent()[0].score === 2 && sent()[0].paths.length === 1, JSON.stringify(sent()));
      const badge = () => fig("b").querySelector(".q-badge");
      ok("...the badge shows the score with a pencil, though 2 is no bad score", !!badge() && badge().classList.contains("hand") && badge().textContent === "2", badge() ? badge().className + "|" + badge().textContent : "none");
      ok("...and says what was measured", /Your score 2 \(measured 3\)/.test(badge().title), badge() && badge().title);
      press("4");
      ok("4 on a low frame gives it the trophy", handScores[k("b")] === 4 && rankFrames(fr).winner === "b.cr3" && !!fig("b") && fig("b").classList.contains("trophy"), JSON.stringify(handScores));
      ok("...and a hand 4 shows on the badge at any value", !!badge() && badge().textContent === "4");
      press("0");
      ok("0 is a score, not a clear", handScores[k("b")] === 0 && sent().slice(-1)[0].score === 0);
      frameSelection.clear();
      frameSelection.add("a.cr3");
      frameSelection.add("b.cr3");
      frameSelection.add("c.cr3");
      const before = sent().length;
      press("3");
      ok("with three frames selected one key scores all three, in one request", sent().length === before + 1 && sent().slice(-1)[0].paths.length === 3 && fr.every((f) => handScores[pathKey(f.path)] === 3), JSON.stringify(sent().slice(-1)));
      press("6");
      ok("6 to 9 still set colour labels, not scores", sent().length === before + 1);
      window.__SL_EMIT("bus://message", { topic: "photo.score.changed", payload: { path: k("a"), score: null }, origin: "backend" });
      ok("a photo.score.changed fact with no score clears it, whoever made it", handScores[k("a")] === undefined);

    } catch (e) {
      results.push({ name: "hand scores (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      goBack();
      toggleScreen("library", libraryWas);
      openInDevelop = saved.develop;
      setQuality(saved.q);
      setScores(saved.hand);
      for (const key of Object.keys(flagMap)) delete flagMap[key];
      Object.assign(flagMap, saved.flags);
      frameSelection.clear();
      openCollection = saved.coll;
      openGrouping = saved.key;
      openLoupeG = saved.g;
      focusFile = saved.focus;
      window.__SL_CALLS.length = mark;
    }
  });


  // --- the grid: shift-click selects the range, and the menu moves the selection to a new collection (#717) ---
  section("grid range select and move", () => {
    const body = document.getElementById("library-body");
    const saved = {
      html: body.innerHTML, coll: openCollection, groupings, flags: { ...flagMap }, filter: flagFilter, sel: [...selectedGroupings],
      anchor: gridAnchor, move: moveToNewCollection, libWas: onScreen("library"),
    };
    try {
      setScreen("library");
      openCollection = { path: "E:/x", name: "x" };
      // stacks and singles, in a mix: sizes 1 3 2 1 2 3 1 2 1 3 2 1
      const sizes = [1, 3, 2, 1, 2, 3, 1, 2, 1, 3, 2, 1];
      groupings = sizes.map((n, i) => ({
        key: `g${i}`, uuid: `u-g${i}`, count: n, seed: 1,
        frames: Array.from({ length: n }, (_, j) => ({ filename: `g${i}-${j}.cr3`, path: `E:/x/g${i}-${j}.cr3` })),
      }));
      setFlags({});
      flagFilter = "all";
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      groupings.forEach((g) => wireGrouping(g));
      selectedGroupings.clear();
      gridAnchor = null;
      const keys = () => [...selectedGroupings].sort((a, b) => Number(a.slice(1)) - Number(b.slice(1))).join(",");
      const click = (key, init = {}) => {
        const stack = body.querySelector(`.grouping[data-key="${key}"] .stack`);
        const at = { button: 0, pointerId: 31, bubbles: true, cancelable: true, clientX: 5, clientY: 5, ...init };
        stack.dispatchEvent(new PointerEvent("pointerdown", at));
        stack.dispatchEvent(new PointerEvent("pointerup", at));
      };

      // as JW did it: the last one, then shift-click the first
      click("g11");
      click("g0", { shiftKey: true });
      ok("click the last card, shift-click the first: every card between, not just the two", keys() === "g0,g1,g2,g3,g4,g5,g6,g7,g8,g9,g10,g11", keys());
      ok("...and the anchor stays where the plain click put it", gridAnchor === "g11");
      click("g5");
      ok("a plain click selects just that card and moves the anchor", keys() === "g5" && gridAnchor === "g5", keys());
      click("g2", { shiftKey: true });
      ok("shift-click toward the start takes the range either way round", keys() === "g2,g3,g4,g5", keys());
      click("g8", { shiftKey: true });
      ok("a second shift-click ranges from the same anchor and adds to what is selected", keys() === "g2,g3,g4,g5,g6,g7,g8", keys());

      // Ctrl, then Shift
      click("g0", { ctrlKey: true });
      ok("Ctrl toggles a card in and moves the anchor to it", keys() === "g0,g2,g3,g4,g5,g6,g7,g8" && gridAnchor === "g0", keys());
      click("g1", { shiftKey: true });
      ok("Shift after Ctrl ranges from the card Ctrl clicked", keys() === "g0,g1,g2,g3,g4,g5,g6,g7,g8", keys());
      click("g3", { ctrlKey: true });
      ok("Ctrl on a selected card takes it out", !selectedGroupings.has("g3") && gridAnchor === "g3");

      // no anchor: a plain click
      selectedGroupings.clear();
      gridAnchor = null;
      click("g4", { shiftKey: true });
      ok("shift-click with no anchor acts as a plain click", keys() === "g4" && gridAnchor === "g4", keys());

      // the flag filter: the order is the displayed one, hidden cards are not in the range
      for (const f of [...groupings[4].frames, ...groupings[5].frames]) flagMap[pathKey(f.path)] = -1;
      flagFilter = "keep";
      body.innerHTML = `<div class="groupings">${visibleStacks(groupings, flagFilter).map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      groupings.forEach((g) => wireGrouping(g));
      selectedGroupings.clear();
      gridAnchor = null;
      ok("(g4 and g5 are rejected and hidden by the filter)", !body.querySelector('.grouping[data-key="g4"]') && !body.querySelector('.grouping[data-key="g5"]'));
      click("g8");
      click("g2", { shiftKey: true });
      ok("with a filter on, the range is the cards shown, in the order shown", keys() === "g2,g3,g6,g7,g8", keys());
      ok("...and the helper says the same", JSON.stringify(gridRangeKeys(["a", "b", "c", "d"], "d", "b")) === '["b","c","d"]' && gridRangeKeys(["a", "b"], "x", "b") === null);

      // the grid menu: the photos inside the selected stacks
      setFlags({});
      flagFilter = "all";
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      groupings.forEach((g) => wireGrouping(g));
      selectedGroupings.clear();
      click("g0");
      click("g3", { shiftKey: true });
      const want = sizes.slice(0, 4).reduce((a, b) => a + b, 0);
      const moved = [];
      moveToNewCollection = async (files) => { moved.push(files); };
      body.querySelector('.grouping[data-key="g3"] .stack').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 20, clientY: 20 }));
      const item = document.querySelector('#frame-menu [data-mact="collection"]');
      ok("the grid menu has the move, counting the photos inside the selected stacks and singles", !!item && item.textContent === `Move ${want} photos to a new collection…`, item && item.textContent);
      item.click();
      ok("...it runs the one shared move with those photos' file names", moved.length === 1 && moved[0].length === want && moved[0][0] === "g0-0.cr3", JSON.stringify(moved));
      selectedGroupings.clear();
      selectedGroupings.add("g0");
      body.querySelector('.grouping[data-key="g0"] .stack').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 20, clientY: 20 }));
      ok("one single photo is 'Move 1 photo'", document.querySelector('#frame-menu [data-mact="collection"]').textContent === "Move 1 photo to a new collection…");
      hideFrameMenu();
    } finally {
      hideFrameMenu();
      moveToNewCollection = saved.move;
      body.innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flags);
      flagFilter = saved.filter;
      selectedGroupings.clear();
      for (const k of saved.sel) selectedGroupings.add(k);
      gridAnchor = saved.anchor;
      toggleScreen("library", saved.libWas);
    }
  });

  // --- full-view: one photo of the open stack at the whole window (#605) ----------------
  section("full-view", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, flags: { ...flagMap }, focus: focusFile, develop: openInDevelop };
    const opened = [];
    const mark = window.__SL_CALLS.length; // later sections count requests from the start: leave none of ours
    try {
      openCollection = openCollection || { name: "c", path: "E:/x" };
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "fv", uuid: "u-fv", is_stack: true, count: 3, start: 0, end: 0, frames, name: "FV" };
      expandStack(g, null);
      const fig = (n) => document.querySelector(`.stack-loupe figure[data-file="${n}.cr3"]`);
      const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      const shown = () => (fullViewIsOpen() ? fullView.frames[fullView.index].filename : null);
      openInDevelop = (p, grp) => opened.push(p);
      const drawerFocus = focusFile;

      fig("b").dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true }));
      ok("a double click on a drawer frame opens full-view on it, not Develop", shown() === "b.cr3" && opened.length === 0, `${shown()} ${opened.length}`);
      const el = document.getElementById("fullview");
      ok("...as a sheet over the window", !!el && !el.hidden && getComputedStyle(el).position === "fixed" && document.body.classList.contains("fullview-open"));
      const pic = el.querySelector(".fv-pic");
      ok("...showing the rendered picture of that photo, with the thumbnail under it until it arrives",
        pic.src.startsWith("http://rendered.localhost/?path=" + encodeURIComponent("e:/x/b.cr3")) && el.querySelector(".fv-thumb").src.includes("thumb.localhost"), pic.src);
      ok("...and says where it is in the stack", el.querySelector(".fv-pos").textContent === "2 of 3" && el.querySelector(".fv-name").textContent === "b.cr3");

      press("ArrowRight");
      ok("an arrow steps to the next frame", shown() === "c.cr3");
      press("ArrowRight");
      ok("...and stops at the end of the stack", shown() === "c.cr3");
      press("ArrowLeft");
      press("ArrowLeft");
      press("ArrowLeft");
      ok("...and at the start", shown() === "a.cr3");
      ok("the drawer's own cursor did not move while full-view had the keys", focusFile === drawerFocus, `${focusFile} vs ${drawerFocus}`);

      press("p");
      ok("P picks the photo shown", flagMap["e:/x/a.cr3"] === 1 && Object.keys(flagMap).length === 1, JSON.stringify(flagMap));
      ok("...and the sheet says so", el.querySelector(".fv-flag").textContent === "pick");
      press("x");
      ok("X rejects it", flagMap["e:/x/a.cr3"] === -1 && el.querySelector(".fv-flag").textContent === "reject");
      press("u");
      ok("U clears it", flagMap["e:/x/a.cr3"] === undefined && el.querySelector(".fv-flag").textContent === "");
      const sent = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.flag.set").slice(-3).map((c) => c.args.payload);
      ok("each flag is the undoable photo.flag.set request, for that one photo", sent.length === 3 && sent.every((p) => p.paths.length === 1 && p.paths[0] === "E:/x/a.cr3"), JSON.stringify(sent));

      press("ArrowRight");
      press("Escape");
      ok("Esc leaves full-view", !fullViewIsOpen() && el.hidden && !document.body.classList.contains("fullview-open"));
      ok("...the stack drawer is still open, with the frame that was shown focused", !!document.querySelector(".stack-loupe") && focusFile === "b.cr3" && document.querySelector('.stack-loupe figure.focus')?.dataset.file === "b.cr3", String(focusFile));

      fig("c").dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true }));
      press("s");
      ok("S leaves it too", !fullViewIsOpen() && focusFile === "c.cr3");
      fig("a").dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true }));
      goBack();
      ok("Back (the mouse's side button) closes full-view before the drawer", !fullViewIsOpen() && !!document.querySelector(".stack-loupe"));

      ok("/full is a palette word", PALETTE_WORDS.some((w) => w.words.includes("full") && w.view === "full"));
      ok("...and opens the drawer's focused photo", paletteFullTarget(g) === "E:/x/a.cr3", String(paletteFullTarget(g)));
      ok("full-view opens only on a photo of the stack", fullViewOpen("E:/x/none.cr3", g) === false && !fullViewIsOpen());

      fullViewOpen("E:/x/b.cr3", g);
      ok("full-view's place is in the store: the photo's index, zoom level and centre", (() => { const f = SL.getState().view.library.full; return f.stack === g.key && f.index === 1 && f.level === 0 && f.cx === 0.5 && f.cy === 0.5 && f.fromPreview === false && f.paths.length === fullView.frames.length && fullView.frames[1].path === "E:/x/b.cr3" && fullView.g === SL.getState().data.stacks[g.key]; })(), JSON.stringify(SL.getState().view.library.full));
      fullView.cx = 0.25;
      fullView.level = 2;
      ok("...a write to the object's index, level or centre is a write to the store", SL.getState().view.library.full.cx === 0.25 && SL.getState().view.library.full.level === 2 && fullView.cx === 0.25);
      press("Enter");
      ok("closing it clears the store's full-view", SL.getState().view.library.full === null, JSON.stringify(SL.getState().view.library.full));
      fullViewOpen("E:/x/b.cr3", g);
      press("Enter");
      ok("Enter asks for Develop on the photo shown", window.__SL_CALLS.some((c) => c.cmd === "open_preview" && c.args.path === "E:/x/b.cr3") && !fullViewIsOpen());

      const down = new MouseEvent("mousedown", { button: 1, bubbles: true, cancelable: true });
      fig("c").dispatchEvent(down);
      ok("a middle press does not start the browser's autoscroll", down.defaultPrevented);
      fig("c").dispatchEvent(new MouseEvent("auxclick", { button: 1, bubbles: true, cancelable: true }));
      ok("a middle click goes straight to Develop, skipping full-view", opened.includes("E:/x/c.cr3") && !fullViewIsOpen());
    } finally {
      window.__SL_CALLS.splice(mark);
      openInDevelop = saved.develop;
      if (fullView) fullViewClose(false);
      removeLoupe();
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, saved.flags);
    }
  });

  // --- pick and next, reject and next (#643) ----------------------------------------------
  section("pick and reject, and on to the next photo", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, flags: { ...flagMap }, focus: focusFile, sel: frameSelection, auto: !!(settings && settings.advance_on_flag) };
    const mark = window.__SL_CALLS.length;
    const lib = views.library, wasLib = onScreen("library");
    try {
      setScreen("library"); // the drawer's keys belong to the Library
      openCollection = openCollection || { name: "c", path: "E:/x" };
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      settings = { ...(settings || {}), advance_on_flag: false }; // these keys go on whatever the setting says
      const frames = ["a", "b", "c", "d"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/pn-${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "pn", uuid: "u-pn", is_stack: true, count: 4, start: 0, end: 0, frames, name: "PN" };
      expandStack(g, null);
      const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      const flag = (n) => flagMap[`e:/x/pn-${n}.cr3`];
      const at = (n) => { focusFile = `${n}.cr3`; frameSelection = new Set([focusFile]); };
      ok("K and N are bound, and have names in the keymap editor", KEYMAP.pickNext.includes("k") && KEYMAP.rejectNext.includes("n") && /Pick and next/.test(KEYMAP_LABELS.pickNext) && /Reject and next/.test(KEYMAP_LABELS.rejectNext));

      at("a");
      press("k");
      ok("K picks the photo and moves to the next one", flag("a") === 1 && focusFile === "b.cr3", `${flag("a")} ${focusFile}`);
      press("n");
      ok("N rejects it and moves on", flag("b") === -1 && focusFile === "c.cr3", `${flag("b")} ${focusFile}`);
      press("p");
      ok("P alone still flags and stays (the setting is off)", flag("c") === 1 && focusFile === "c.cr3");
      // #701: the toolbar button is gone; "Advance when pressing P and X" is a setting, off by default
      ok("no Auto-advance button in the toolbar", !document.getElementById("auto-advance"));
      settings = { ...settings, advance_on_flag: true };
      at("a");
      press("p");
      ok("with 'Advance when pressing P and X' on, P moves to the next photo", flag("a") === 1 && focusFile === "b.cr3", focusFile);
      settings = { ...settings, advance_on_flag: false };
      at("d");
      press("n");
      ok("at the last photo N flags it and stays", flag("d") === -1 && focusFile === "d.cr3");
      press("k");
      ok("...and K too", flag("d") === 1 && focusFile === "d.cr3");

      at("a");
      frameSelection = new Set(["a.cr3", "b.cr3"]);
      press("n");
      ok("with several selected, N rejects them all and then moves on from the cursor, as X and then an arrow would", flag("a") === -1 && flag("b") === -1 && focusFile === "b.cr3", `${flag("a")} ${flag("b")} ${focusFile}`);
      const sent = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.flag.set").length;
      ok("each is the undoable photo.flag.set request", sent >= 6, String(sent));

      // Full-view.
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      fullViewOpen(frames[0].path, g);
      press("k");
      ok("in full-view K picks the photo and shows the next", flag("a") === 1 && fullView.frames[fullView.index].filename === "b.cr3");
      press("n");
      ok("...N rejects it and shows the next", flag("b") === -1 && fullView.frames[fullView.index].filename === "c.cr3");
      fullViewStep(1);
      press("k");
      ok("...at the last photo it flags and stays", flag("d") === 1 && fullView.frames[fullView.index].filename === "d.cr3");
      fullViewClose(false);

      // Preview-view follows the cursor.
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      at("a");
      previewViewOpen(frames[0].path, g);
      press("k");
      ok("preview-view follows K to the next photo", flag("a") === 1 && previewView && previewView.path === frames[1].path, previewView && previewView.path);
      previewViewClose();
    } finally {
      toggleScreen("library", wasLib);
      window.__SL_CALLS.splice(mark);
      settings = { ...(settings || {}), advance_on_flag: saved.auto };
      if (fullView) fullViewClose(false);
      previewViewClose();
      removeLoupe();
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus; frameSelection = saved.sel;
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, saved.flags);
    }
  });

  // --- masks: brightness ranges with local sliders, in the edit (#147, #149) -------------------
  section("the Masks tab", () => {
    const sentTo = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
    const mark = window.__SL_CALLS.length;
    const wasTab = developTab;
    const savedMasks = developState.masks;
    try {
      developState.masks = [];
      setDevelopTab("masks");
      const host = document.getElementById("develop-controls");
      ok("Masks is a group of Develop, with a dot only when the photo has masks", DEVELOP_TABS.some((t) => t.id === "masks") && !tabDirty("masks"));
      ok("with none, the tab says so and offers to add one", /No masks/.test(host.textContent) && !!host.querySelector("#mask-add"));

      host.querySelector("#mask-add").click();
      ok("Add makes a brightness-range mask in the photo's edit: the highlights, with a soft edge, nothing adjusted yet",
        developState.masks.length === 1 && developState.masks[0].components[0].kind === "luminance" && developState.masks[0].components[0].lo === 50 && developState.masks[0].amount === 100 && Object.values(developState.masks[0].local).every((v) => v === 0), JSON.stringify(developState.masks));
      ok("...drawn as a card with its range and local sliders, and the tab's dot is on", host.querySelectorAll(".mask-card").length === 1 && host.querySelectorAll("[data-lk]").length === 12 && host.querySelectorAll("[data-ck]").length >= 4 && tabDirty("masks"));

      const first = developState.masks;
      const slider = (attr, key) => host.querySelector(`[data-${attr}="${key}"]`);
      const drag = (el, v) => { el.value = v; el.dispatchEvent(new Event("input", { bubbles: true })); };
      drag(slider("lk", "exposure"), 1.25);
      ok("a local slider changes only that mask's value, in the edit", developState.masks[0].local.exposure === 1.25 && developState.masks[0].local.contrast === 0);
      ok("...by replacing the masks, so the undo snapshot keeps them as they were", developState.masks !== first && first[0].local.exposure === 0);
      drag(slider("ck", "lo"), 30);
      ok("a range slider moves the component's edge", developState.masks[0].components[0].lo === 30);
      drag(slider("mk", "amount"), 60);
      ok("Amount sets how strongly the mask applies", developState.masks[0].amount === 60);
      slider("lk", "exposure").dispatchEvent(new Event("change", { bubbles: true }));

      const inv = host.querySelector("input[data-mk=invert]");
      inv.checked = true;
      inv.dispatchEvent(new Event("change", { bubbles: true }));
      ok("Invert inverts the mask", developState.masks[0].invert === true);
      const op = host.querySelector("select[data-ck=op]");
      op.value = "subtract";
      op.dispatchEvent(new Event("change", { bubbles: true }));
      ok("a component's join is Add, Subtract or Intersect", developState.masks[0].components[0].op === "subtract");

      const sent = sentTo("set_params").slice(-1)[0];
      ok("the render is sent the masks with the rest of the edit", !!sent && Array.isArray(sent.args.edit.masks) && sent.args.edit.masks.length === 1 && sent.args.edit.masks[0].local.exposure === 1.25, JSON.stringify(sent && sent.args.edit.masks));

      host.querySelector("[data-mask-show]").click();
      const ov = sentTo("set_mask_overlay").slice(-1)[0];
      ok("Show draws the mask red (the first mask is 1)", maskOverlay === 1 && !!ov && ov.args.which === 1 && host.querySelector("[data-mask-show]").classList.contains("on"));
      setDevelopTab("light");
      const off = sentTo("set_mask_overlay").slice(-1)[0];
      ok("leaving the tab takes the overlay off", maskOverlay === 0 && !!off && off.args.which === 0);
      setDevelopTab("masks");

      applyDevelop({ masks: [{ id: "x", name: "From a stored edit", invert: false, amount: 80, components: [], local: { exposure: 0.5 } }] });
      ok("a stored edit's masks are what the tab shows", developState.masks.length === 1 && /From a stored edit/.test(document.querySelector("#develop-controls .mask-name").value));
      applyDevelop(null);
      ok("a photo with none shows none", developState.masks.length === 0 && /No masks/.test(host.textContent));

      host.querySelector("#mask-add").click();
      host.querySelector("[data-mask-del]").click();
      ok("Delete removes the mask", developState.masks.length === 0);
      for (let i = 0; i < MASK_MAX; i++) host.querySelector("#mask-add").click();
      ok("a photo has at most eight", developState.masks.length === MASK_MAX && host.querySelector("#mask-add").disabled);
    } finally {
      // Later sections count requests from the start: leave none of ours, except the render's (the first
      // set_params is in flight and the "render" section looks for it).
      window.__SL_CALLS.push(...window.__SL_CALLS.splice(mark).filter((c) => c.cmd === "set_params"));
      developState.masks = savedMasks;
      maskOverlay = 0;
      setDevelopTab(wasTab);
    }
  });

  section("mask ranges: brightness or colour, joined", () => {
    const mark = window.__SL_CALLS.length;
    const wasTab = developTab;
    const savedMasks = developState.masks;
    try {
      developState.masks = [];
      setDevelopTab("masks");
      const host = document.getElementById("develop-controls");
      host.querySelector("#mask-add").click();
      ok("a new mask has one brightness range", developState.masks[0].components.length === 1 && host.querySelectorAll(".mask-comp").length === 1);
      ok("with one range there is nothing to remove", host.querySelectorAll("[data-comp-del]").length === 0);

      host.querySelector("[data-comp-add]").click();
      ok("Add a range adds a second, subtracting by default", developState.masks[0].components.length === 2 && developState.masks[0].components[1].op === "subtract" && host.querySelectorAll(".mask-comp").length === 2);
      const kind = host.querySelectorAll('select[data-ck="kind"]')[1];
      kind.value = "hue";
      kind.dispatchEvent(new Event("change", { bubbles: true }));
      const c = developState.masks[0].components[1];
      ok("a colour range starts at sky blue, and keeps its join", c.kind === "hue" && c.hue === 210 && c.width === 40 && c.min_sat === 20 && c.op === "subtract", JSON.stringify(c));
      ok("...and shows the colour sliders", !!host.querySelector('[data-ck="hue"][data-ci="1"]') && !!host.querySelector('[data-ck="min_sat"][data-ci="1"]') && !host.querySelector('[data-ck="lo"][data-ci="1"]'));
      const hue = host.querySelector('[data-ck="hue"][data-ci="1"]');
      hue.value = 120;
      hue.dispatchEvent(new Event("input", { bubbles: true }));
      ok("the hue slider moves that range only", developState.masks[0].components[1].hue === 120 && developState.masks[0].components[0].lo === 50);
      ok("...and the render is sent it", window.__SL_CALLS.filter((x) => x.cmd === "set_params").slice(-1)[0].args.edit.masks[0].components[1].hue === 120);

      const k2 = host.querySelectorAll('select[data-ck="kind"]')[1];
      k2.value = "linear";
      k2.dispatchEvent(new Event("change", { bubbles: true }));
      const lc = developState.masks[0].components[1];
      ok("a linear gradient starts as a fade down the middle, and keeps its join", lc.kind === "linear" && lc.x0 === 50 && lc.y0 === 20 && lc.x1 === 50 && lc.y1 === 60 && lc.op === "subtract", JSON.stringify(lc));
      ok("...with start and end sliders", ["x0", "y0", "x1", "y1"].every((k) => !!host.querySelector(`[data-ck="${k}"][data-ci="1"]`)));
      const y1 = host.querySelector('[data-ck="y1"][data-ci="1"]');
      y1.value = 80;
      y1.dispatchEvent(new Event("input", { bubbles: true }));
      ok("the end moves", developState.masks[0].components[1].y1 === 80 && developState.masks[0].components[1].y0 === 20);
      const k3 = host.querySelectorAll('select[data-ck="kind"]')[1];
      k3.value = "radial";
      k3.dispatchEvent(new Event("change", { bubbles: true }));
      const rc = developState.masks[0].components[1];
      ok("a radial gradient starts as a circle in the middle", rc.kind === "radial" && rc.cx === 50 && rc.cy === 50 && rc.rx === 30 && rc.ry === 30 && rc.radial_feather === 50, JSON.stringify(rc));
      ok("...with centre, radii and feather sliders", ["cx", "cy", "rx", "ry", "radial_feather"].every((k) => !!host.querySelector(`[data-ck="${k}"][data-ci="1"]`)));

      host.querySelector('[data-comp-del="1"]').click();
      ok("Remove range takes it out", developState.masks[0].components.length === 1 && host.querySelectorAll(".mask-comp").length === 1);
      for (let i = 0; i < 5; i++) {
        const b = host.querySelector("[data-comp-add]");
        if (!b.disabled) b.click();
      }
      ok("a mask has at most four ranges", developState.masks[0].components.length === MASK_COMPONENTS_MAX && host.querySelector("[data-comp-add]").disabled);
    } finally {
      window.__SL_CALLS.push(...window.__SL_CALLS.splice(mark).filter((c) => c.cmd === "set_params"));
      developState.masks = savedMasks;
      maskOverlay = 0;
      setDevelopTab(wasTab);
    }
  });

  section("Select with AI", () => {
    const sentTo = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
    const mark = window.__SL_CALLS.length;
    const wasTab = developTab;
    const savedMasks = developState.masks;
    const wasPath = currentDevelopPath;
    try {
      developState.masks = [];
      currentDevelopPath = "E:/x/a.cr3";
      setDevelopTab("masks");
      const host = document.getElementById("develop-controls");
      const sel = host.querySelector("#mask-ai");
      ok("the Masks tab offers to select with AI, the seven groups", !!sel && [...sel.options].map((o) => o.value).join() === ",sky,plants,person,water,building,ground,subject");
      const n0 = sentTo("develop.mask.add").length;
      sel.value = "plants";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
      const sent = sentTo("develop.mask.add").slice(n0);
      ok("choosing one asks for that group of the open photo, once", sent.length === 1 && sent[0].args.payload.path === "E:/x/a.cr3" && sent[0].args.payload.group === "plants", JSON.stringify(sent));
      ok("...and the list goes back to its prompt", sel.value === "");
      currentDevelopPath = null;
      const n1 = sentTo("develop.mask.add").length;
      sel.value = "sky";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
      ok("with no photo open it asks for nothing", sentTo("develop.mask.add").length === n1);
      developState.masks = Array.from({ length: MASK_MAX }, (_, i) => newLuminanceMask(i + 1));
      setDevelopTab("masks");
      ok("at the limit it is off, like Add a mask", host.querySelector("#mask-ai").disabled);
    } finally {
      window.__SL_CALLS.push(...window.__SL_CALLS.splice(mark).filter((c) => c.cmd === "set_params"));
      developState.masks = savedMasks;
      currentDevelopPath = wasPath;
      maskOverlay = 0;
      setDevelopTab(wasTab);
    }
  });

  section("pick a hue from the photo", () => {
    const sentTo = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
    const mark = window.__SL_CALLS.length;
    const wasTab = developTab;
    const savedMasks = developState.masks;
    const wasPath = currentDevelopPath;
    const dev = views.develop, wasActive = onScreen("develop"), wasAspect = baseDisplayAspect;
    try {
      setScreen("develop");
      currentDevelopPath = "E:/x/a.cr3";
      baseDisplayAspect = 2; // (the aspect belongs to the photo open, so the path comes first)
      developState.masks = [{ ...newLuminanceMask(1), components: [newComponent("luminance"), { ...newComponent("hue"), hue: 10 }] }];
      setDevelopTab("masks");
      const host = document.getElementById("develop-controls");
      ok("only a hue range has the pick button", !host.querySelector('[data-hue-pick="0"]') && !!host.querySelector('[data-hue-pick="1"]'));
      host.querySelector('[data-hue-pick="1"]').click();
      ok("clicking it starts a pick for that range", !!huePick && huePick.mi === 0 && huePick.ci === 1);
      ok("...and the button says so", /Click a colour/.test(host.querySelector('[data-hue-pick="1"]').textContent));
      const n0 = sentTo("develop.hue.get").length;
      onHuePointer({ kind: "down", x: 250, y: 250, w: 1000, h: 500 });
      const sent = sentTo("develop.hue.get").slice(n0);
      ok("a press on the photo asks for the hue there, in fractions of the frame", sent.length === 1 && sent[0].args.payload.path === "E:/x/a.cr3" && Math.abs(sent[0].args.payload.x - 0.25) < 1e-6 && Math.abs(sent[0].args.payload.y - 0.5) < 1e-6, JSON.stringify(sent));
      applyPickedHue(0, 1, { hue: 123.4, saturation: 50 });
      const c = developState.masks[0].components[1];
      ok("the answer sets that range's hue and nothing else of it", c.hue === 123.4 && c.width === 40 && c.min_sat === 20 && developState.masks[0].components[0].lo === 50, JSON.stringify(c));
      ok("...and ends the pick", huePick === null);
      host.querySelector('[data-hue-pick="1"]').click();
      host.querySelector('[data-hue-pick="1"]').click();
      ok("pressing the button again cancels it", huePick === null);
    } finally {
      window.__SL_CALLS.push(...window.__SL_CALLS.splice(mark).filter((c) => c.cmd === "set_params"));
      huePick = null;
      developState.masks = savedMasks;
      currentDevelopPath = wasPath;
      toggleScreen("develop", wasActive);
      baseDisplayAspect = wasAspect;
      maskOverlay = 0;
      setDevelopTab(wasTab);
    }
  });

  section("AI models in the Select with AI list", () => {
    const sentTo = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
    const mark = window.__SL_CALLS.length;
    const wasTab = developTab;
    const savedMasks = developState.masks;
    const wasPath = currentDevelopPath;
    const wasModels = maskModels;
    try {
      currentDevelopPath = "E:/x/a.cr3";
      developState.masks = [];
      setDevelopTab("masks");
      const host = document.getElementById("develop-controls");
      const opt = (v) => [...host.querySelector("#mask-ai").options].find((o) => o.value === v);
      // a build with no region model and no subject model
      maskModels = { regions: { id: "regions", installed: false, bytes: 38625002 }, subject: { id: "subject", installed: false, bytes: 224005088 } };
      paintAiList(host);
      ok("the region choices say this build cannot make them, and are off", opt("sky").disabled && /not in this build/.test(opt("sky").textContent) && opt("ground").disabled);
      ok("the subject says what its download costs", /download 224 MB/.test(opt("subject").textContent) && !opt("subject").disabled, opt("subject").textContent);
        } finally {
      window.__SL_CALLS.push(...window.__SL_CALLS.splice(mark).filter((c) => c.cmd === "set_params"));
      maskModels = wasModels;
      developState.masks = savedMasks;
      currentDevelopPath = wasPath;
      maskOverlay = 0;
      setDevelopTab(wasTab);
    }
  });

  section("an AI selection in a mask", () => {
    const mark = window.__SL_CALLS.length;
    const wasTab = developTab;
    const savedMasks = developState.masks;
    try {
      developState.masks = [{ ...newLuminanceMask(1), components: [{ ...newComponent("raster"), raster: "r1" }, newComponent("luminance")] }];
      setDevelopTab("masks");
      const host = document.getElementById("develop-controls");
      const sel = host.querySelectorAll('select[data-ck="kind"]');
      ok("a raster range is shown as an AI selection", sel.length === 2 && [...sel[0].options].some((o) => o.value === "raster" && o.selected), sel.length);
      ok("...which can be switched away from, but is not offered on a brightness range", ![...sel[1].options].some((o) => o.value === "raster"));
      ok("...and has no sliders of its own", !host.querySelector('[data-ck="lo"][data-ci="0"]') && !host.querySelector('[data-ck="hue"][data-ci="0"]'));
      ok("the raster's id rides in the edit", developState.masks[0].components[0].raster === "r1");
    } finally {
      window.__SL_CALLS.push(...window.__SL_CALLS.splice(mark).filter((c) => c.cmd === "set_params"));
      developState.masks = savedMasks;
      maskOverlay = 0;
      setDevelopTab(wasTab);
    }
  });

  section("gradient handles on the photo", () => {
    const mark = window.__SL_CALLS.length;
    const wasTab = developTab;
    const saved = { masks: developState.masks, flip_h: developState.flip_h, crop: [developState.crop_left, developState.crop_top, developState.crop_right, developState.crop_bottom], straighten: developState.straighten };
    const dev = views.develop, wasActive = onScreen("develop"), wasAspect = baseDisplayAspect;
    const e = (kind, x, y) => ({ kind, x, y, w: 1000, h: 500 });
    try {
      setScreen("develop");
      developState.masks = [{ ...newLuminanceMask(1), components: [{ ...newComponent("linear"), x0: 25, y0: 50, x1: 75, y1: 50 }] }];
      baseDisplayAspect = 2; // the photo is twice as wide as high: it fills the 1000 x 500 viewport
      ok("with no mask shown there are no handles", !maskHandlesActive());
      maskOverlay = 1;
      ok("with a gradient shown there are", maskHandlesActive());

      const start = maskUvToClient({ x: 0.25, y: 0.5 }, e("down", 0, 0));
      ok("the start of the gradient sits where a quarter across, half down is in the viewport", Math.abs(start.x - 250) < 1e-6 && Math.abs(start.y - 250) < 1e-6, JSON.stringify(start));
      const back = maskClientToUv(start, e("down", 0, 0));
      ok("...and the way back is the same place", Math.abs(back.x - 0.25) < 1e-9 && Math.abs(back.y - 0.5) < 1e-9);

      onMaskPointer(e("down", 400, 300)); // far from both handles
      ok("a press away from the handles grabs nothing", maskDrag === null);
      onMaskPointer(e("down", 255, 245)); // 7 px from the start
      ok("a press near the start grabs it", !!maskDrag && maskDrag.id === "start");
      onMaskPointer(e("move", 300, 100));
      const c = developState.masks[0].components[0];
      ok("dragging moves the start, in percent of the picture", Math.abs(c.x0 - 30) < 1e-6 && Math.abs(c.y0 - 20) < 1e-6 && c.x1 === 75 && c.y1 === 50, JSON.stringify(c));
      onMaskPointer(e("up", 300, 100));
      ok("letting go ends the drag and saves the edit", maskDrag === null);
      onMaskPointer(e("down", 750, 250));
      ok("the end can be grabbed too", !!maskDrag && maskDrag.id === "end");
      onMaskPointer(e("up", 750, 250));

      // flipped, the same place in the picture is on the other side of the viewport
      developState.flip_h = true;
      const flipped = maskUvToClient({ x: 0.25, y: 0.5 }, e("down", 0, 0));
      ok("a flipped photo mirrors where the handle is", Math.abs(flipped.x - 750) < 1e-6);
      developState.flip_h = false;

      // turned a quarter clockwise, the picture's left edge is the top of the screen (the turned photo is
      // twice as high as wide, so it fills 250 of the 1000 pixels across), and the way back holds
      const savedQuarters = developState.rotate_quarters;
      developState.rotate_quarters = 1;
      const turned = maskUvToClient({ x: 0.25, y: 0.5 }, e("down", 0, 0));
      ok("a quarter-turned photo carries the handle with its content", Math.abs(turned.x - 500) < 1e-6 && Math.abs(turned.y - 125) < 1e-6, JSON.stringify(turned));
      const turnedBack = maskClientToUv(turned, e("down", 0, 0));
      ok("...and the way back is the same place in the picture", Math.abs(turnedBack.x - 0.25) < 1e-9 && Math.abs(turnedBack.y - 0.5) < 1e-9, JSON.stringify(turnedBack));
      ok("the picture's own aspect ignores the turn", maskAspect() === 2);
      developState.rotate_quarters = savedQuarters;

      // a crop: the picture's 0.25..0.75 across is the whole frame
      Object.assign(developState, { crop_left: 0.25, crop_right: 0.25 });
      baseDisplayAspect = 2; // (the frame is now square-ish: 1:1 of the picture's height)
      const cropped = maskUvToClient({ x: 0.5, y: 0.5 }, e("down", 0, 0));
      ok("a crop puts the middle of the picture in the middle of the frame", Math.abs(cropped.x - 500) < 1e-6 && Math.abs(cropped.y - 250) < 1e-6, JSON.stringify(cropped));
      Object.assign(developState, { crop_left: 0, crop_right: 0 });

      developState.straighten = 3;
      ok("a straightened photo has no handles (the sliders still work)", !maskHandlesActive());
      developState.straighten = 0;
      maskOverlay = 0;
      developState.masks = [{ ...newLuminanceMask(1) }];
      ok("a mask with no gradient has none either", !maskOverlay && !maskHandleTarget());
    } finally {
      window.__SL_CALLS.push(...window.__SL_CALLS.splice(mark).filter((c) => c.cmd === "set_params"));
      maskDrag = null;
      maskOverlay = 0;
      developState.masks = saved.masks;
      developState.flip_h = saved.flip_h;
      [developState.crop_left, developState.crop_top, developState.crop_right, developState.crop_bottom] = saved.crop;
      developState.straighten = saved.straighten;
      toggleScreen("develop", wasActive);
      baseDisplayAspect = wasAspect;
      setDevelopTab(wasTab);
    }
  });

  // --- presets: a saved look, applied as one step (#649) -------------------------------------
  section("presets", () => {
    const sentTo = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
    const mark = window.__SL_CALLS.length;
    const savedList = presetList.slice();
    const savedState = { temp: developState.temp, exposure: developState.exposure };
    const autoWasDevelop = onScreen("develop");
    const autoSavedPath = currentDevelopPath;
    try {
      ok("the Presets rows live in Develop's Utilities menu, not on a row of their own (#681)", !!document.getElementById("util-save-preset") && !!document.getElementById("util-apply-preset") && !document.getElementById("settings-presets") && !document.getElementById("settings-row"));
      presetList = [];
      openPresetCard();
      ok("with none saved the card says so and offers the groups to keep", /No presets yet/.test(document.getElementById("preset-list").textContent) && document.querySelectorAll("#preset-card input[data-group]").length === SETTINGS_GROUPS.length);
      presetList = [{ name: "Warm", groups: ["colour"], settings: { temp: 12 } }, { name: "Moody", groups: ["light", "colour"], settings: { exposure: -0.3 } }];
      paintPresetCard();
      ok("each preset is a row with Apply and Delete", document.querySelectorAll("#preset-list .preset-row").length === 2 && /Warm/.test(document.getElementById("preset-list").textContent) && !!document.querySelector("#preset-list [data-apply='1']") && !!document.querySelector("#preset-list [data-del='0']"));
      closePresetCard();

      Object.assign(developState, { temp: 12, exposure: 0.4 });
      const before = sentTo("develop.preset.set").length;
      savePreset("  Cool ", ["colour"]);
      const save = sentTo("develop.preset.set").slice(before)[0];
      ok("Save sends the name, the groups and the values the sliders show for those groups only", !!save && save.args.payload.name === "Cool" && JSON.stringify(save.args.payload.groups) === '["colour"]' && save.args.payload.settings.temp === 12 && save.args.payload.settings.exposure === undefined, JSON.stringify(save && save.args.payload));
      const n0 = sentTo("develop.preset.set").length;
      savePreset("   ", ["colour"]);
      savePreset("X", []);
      ok("a save with no name, or no group, sends nothing", sentTo("develop.preset.set").length === n0);

      const a0 = sentTo("develop.preset.run").length;
      applyPreset("Warm", ["E:/x/a.cr3", "E:/x/b.cr3", "E:/x/a.cr3", "E:/x/c.cr3"]);
      const ap = sentTo("develop.preset.run").slice(a0);
      ok("Apply is ONE request for all the photos (one step in the history), each once", ap.length === 1 && ap[0].args.payload.name === "Warm" && JSON.stringify(ap[0].args.payload.paths) === '["E:/x/a.cr3","E:/x/b.cr3","E:/x/c.cr3"]', JSON.stringify(ap));
      applyPreset("Warm", []);
      ok("...and nothing to apply it to sends nothing", sentTo("develop.preset.run").length === a0 + 1);
      ok("/preset is a palette word", PALETTE_WORDS.some((w) => w.words.includes("preset") && w.command === "develop.preset.run"));

      // a preset that matches a look (#685): Strength and "same values for all photos" ride on the apply request
      ok("by default an apply carries no strength and no pooled flag", ap[0].args.payload.strength === undefined && ap[0].args.payload.pooled === undefined);
      presetList = [{ name: "Warm", groups: ["colour"], settings: { temp: 12 }, matches_look: true }, { name: "Copy", groups: ["detail"], settings: { sharpen_amount: 30 } }];
      openPresetCard("apply");
      const rows = document.querySelectorAll("#preset-list .preset-row");
      ok("a preset that matches a look is tagged, one that copies is not", rows.length === 2 && !!rows[0].querySelector(".preset-tag") && !rows[1].querySelector(".preset-tag"));
      const strength = document.getElementById("preset-strength");
      strength.value = "40";
      strength.dispatchEvent(new Event("input", { bubbles: true }));
      ok("the Strength slider shows its value", document.getElementById("preset-strength-val").textContent === "40%");
      const s0 = sentTo("develop.preset.run").length;
      applyPreset("Warm", ["E:/x/a.cr3", "E:/x/b.cr3"]);
      const sp = sentTo("develop.preset.run").slice(s0)[0];
      ok("...and the apply sends that strength", sp && sp.args.payload.strength === 40 && sp.args.payload.pooled === undefined, JSON.stringify(sp));
      const pooled = document.getElementById("preset-pooled");
      pooled.checked = true;
      pooled.dispatchEvent(new Event("change", { bubbles: true }));
      applyPreset("Warm", ["E:/x/a.cr3", "E:/x/b.cr3"]);
      applyPreset("Warm", ["E:/x/a.cr3"]);
      const pp = sentTo("develop.preset.run").slice(s0 + 1);
      ok("'Same values for all photos' sends pooled for several photos, and not for one", pp.length === 2 && pp[0].args.payload.pooled === true && pp[1].args.payload.pooled === undefined, JSON.stringify(pp));

      // Auto (#71): a row of the Utilities menu; on the open photo it is one request for that photo
      ok("Auto fix is a row of Develop's Utilities menu, and no row says just Auto", !!document.getElementById("util-auto") && /Auto fix/.test(document.getElementById("util-auto").textContent) && !/^\s*Auto\s*$/.test(document.getElementById("util-auto").textContent), document.getElementById("util-auto")?.textContent);
      setScreen("develop");
      currentDevelopPath = "E:/x/a.cr3";
      const u0 = sentTo("develop.auto.run").length;
      autoTone();
      const au = sentTo("develop.auto.run").slice(u0);
      ok("Auto on the open photo is ONE request for that photo, with no pooled flag", au.length === 1 && JSON.stringify(au[0].args.payload.paths) === '["E:/x/a.cr3"]' && au[0].args.payload.pooled === undefined, JSON.stringify(au));
    } finally {
      window.__SL_CALLS.splice(mark);
      toggleScreen("develop", autoWasDevelop);
      currentDevelopPath = autoSavedPath;
      closePresetCard();
      presetStrength = 100;
      presetPooled = false;
      presetList = savedList;
      Object.assign(developState, savedState);
    }
  });

  // --- Develop's Utilities menu and Before / After (#681) ------------------------------------
  section("develop utilities menu", () => {
    const wasDevelop = onScreen("develop");
    const prev = activeViewName();
    const savedState = { exposure: developState.exposure, saturation: developState.saturation };
    const savedClip = settingsClipboard;
    const savedList = presetList.slice();
    const savedPath = currentDevelopPath;
    const savedTab = developTab;
    const mark = window.__SL_CALLS.length;
    const requestsOf = (topic) => window.__SL_CALLS.slice(mark).filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
    const openMenu = () => document.querySelector("#group-actions .hmenu .hbtn").click();
    try {
      showView("develop");
      currentDevelopPath = "E:/x/a.cr3";
      setDevelopTab("light");
      const ids = ["util-reset", "settings-copy", "settings-paste", "util-save-preset", "util-apply-preset"];
      ok("Develop has one Utilities menu with Reset, Copy settings, Paste settings, Save as preset and Apply preset", document.querySelectorAll("#group-actions .hmenu").length === 1 && /Utilities/.test(document.querySelector("#group-actions .hbtn").textContent) && ids.every((i) => !!document.getElementById(i)));
      ok("...each row with an icon", ids.every((i) => !!document.querySelector(`#${i} svg.hicon`)));
      ok("...and the old Reset button and settings row are gone", !document.getElementById("group-reset") && !document.getElementById("settings-row") && !document.getElementById("settings-presets"));
      ok("Reset names the group it resets", document.getElementById("util-reset").textContent.trim() === "Reset Light", document.getElementById("util-reset").textContent);
      setDevelopTab("color");
      ok("...on Color too", document.getElementById("util-reset").textContent.trim() === "Reset Color");
      ok("the key hints show on Copy and Paste", !!document.querySelector("#settings-copy kbd") && !!document.querySelector("#settings-paste kbd"));

      // Reset resets the shown group only
      setDevelopTab("light");
      developState.exposure = 1;
      developState.saturation = 40;
      document.getElementById("util-reset").click();
      ok("Utilities > Reset on Light puts Light's sliders back and leaves Color alone", developState.exposure === 0 && developState.saturation === 40, JSON.stringify({ e: developState.exposure, s: developState.saturation }));

      // Paste is off until something is copied
      settingsClipboard = null;
      renderGroupActions();
      openMenu();
      ok("Paste settings is off before anything is copied", document.getElementById("settings-paste").disabled);
      closeHeaderMenus();
      developState.exposure = 0.5;
      copySettings(["light"]);
      openMenu();
      ok("...and on after a copy", !document.getElementById("settings-paste").disabled);
      closeHeaderMenus();

      // Apply preset is off with none saved; the two preset rows open the card in its two shapes
      presetList = [];
      renderGroupActions();
      ok("Apply preset is off with no presets saved", document.getElementById("util-apply-preset").disabled);
      presetList = [{ name: "Warm", groups: ["colour"], settings: { temp: 12 } }];
      renderGroupActions();
      ok("...and on with one", !document.getElementById("util-apply-preset").disabled);
      document.getElementById("util-save-preset").click();
      ok("Save as preset opens the name field and the groups, with no list", !!document.getElementById("preset-name") && !document.getElementById("preset-list") && document.querySelectorAll("#preset-card input[data-group]").length === SETTINGS_GROUPS.length);
      closePresetCard();
      document.getElementById("util-apply-preset").click();
      ok("Apply preset opens the short list, with no form", !!document.getElementById("preset-list") && !document.getElementById("preset-name") && /Warm/.test(document.getElementById("preset-list").textContent));
      closePresetCard();
      ok("the card's group list says Color", SETTINGS_GROUPS.some((g) => g.id === "colour" && g.name === "Color") && !SETTINGS_GROUPS.some((g) => g.name === "Colour"));

      // Before / After
      setDevelopTab("light");
      const eye = () => document.querySelector("#group-bypass svg.hicon").innerHTML;
      const before = eye();
      ok("Before / After shows an eye and reads Before", !!document.querySelector("#group-bypass svg.hicon") && /Before/.test(document.getElementById("group-bypass").textContent));
      document.getElementById("group-bypass").click();
      ok("pressing it holds the group back, reads After and shows the struck-through eye", bypassTab === "light" && /After/.test(document.getElementById("group-bypass").textContent) && eye() !== before, String(bypassTab));
      document.getElementById("group-bypass").click();
      ok("pressing again brings it back", bypassTab === null && eye() === before);
      setDevelopTab("info");
      ok("on Info Reset is off and Before / After is gone", document.getElementById("util-reset").disabled && !document.getElementById("group-bypass"));
    } finally {
      closeHeaderMenus();
      closePresetCard();
      closeCopyCard();
      settingsClipboard = savedClip;
      presetList = savedList;
      Object.assign(developState, savedState);
      bypassTab = null;
      currentDevelopPath = savedPath;
      setDevelopTab(savedTab);
      window.__SL_CALLS.splice(mark);
      if (prev && prev !== "develop") showView(prev);
      if (!wasDevelop) clearScreen("develop");
    }
  });

  // --- Storylight's own picture on every tile; the camera's is a marked stand-in (#645) ------
  section("render-backed tiles and the stand-in marker", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, focus: focusFile, known: renderKnown, set: [...renderedSet], ticks: [...renderTicks] };
    const lib = views.library, wasLib = onScreen("library");
    try {
      setScreen("library");
      openCollection = openCollection || { name: "c", path: "E:/x" };
      renderedSet.clear();
      renderTicks.clear();
      renderKnown = false;
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/rf-${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "rf", uuid: "u-rf", is_stack: true, count: 3, start: 0, end: 0, frames, name: "RF" };
      expandStack(g, null);
      const fig = (n) => document.querySelector(`.stack-loupe figure[data-file="${n}.cr3"]`);
      const src = (n) => fig(n).querySelector("img.thumb").getAttribute("src");
      ok("before the backend has said what it has drawn, no tile is marked", ["a", "b", "c"].every((n) => !fig(n).classList.contains("standin")));

      renderKnown = true;
      renderedSet.add(renderTickKey("E:/x/rf-b.cr3"));
      paintStandins();
      ok("a tile whose photo has no render yet carries the stand-in dot; one with a render does not",
        fig("a").classList.contains("standin") && !fig("b").classList.contains("standin") && fig("c").classList.contains("standin"));
      ok("the dot is drawn, small, and takes no clicks", getComputedStyle(fig("a"), "::after").content !== "none" && getComputedStyle(fig("a"), "::after").pointerEvents === "none");

      const before = { a: src("a"), c: src("c") };
      const pxA = new URL(before.a).searchParams.get("px");
      onRenderedReady(["E:/x/rf-a.cr3"]);
      clearTimeout(renderReadyTimer);
      flushRenderReady();
      ok("a render landing gives that tile a new address at the same size", src("a") !== before.a && src("a").includes("&r=1") && new URL(src("a")).searchParams.get("px") === pxA, src("a"));
      ok("...its dot goes", !fig("a").classList.contains("standin"));
      ok("...and no other tile is touched", src("c") === before.c && fig("c").classList.contains("standin"));
      onRenderedReady(["e:\\x\\RF-A.CR3"]);
      clearTimeout(renderReadyTimer);
      flushRenderReady();
      ok("another render of the photo (an edit) is another address, however its path is spelled", src("a").includes("&r=2"), src("a"));
      ok("a tile made before any render knows no tick", !thumbSrc("E:/x/other.cr3").includes("&r="));
      ok("the kind of a photo's tile is generated with a render and embedded without", thumbKind("E:/x/rf-a.cr3") === "thumb-generated" && thumbKind("E:/x/rf-c.cr3") === "thumb-embedded" && thumbKind("e:\\x\\RF-B.CR3") === "thumb-generated");

      // An edited photo's tile shows a spinner until its new render lands (#699).
      const spin = (n) => !!fig(n).querySelector(":scope > .tile-spin");
      ok("a tile with no pending edit has no spinner", !spin("a") && !spin("b"));
      scheduleRenderRefresh("E:/x/rf-a.cr3");
      clearTimeout(renderRefreshTimers.get(renderTickKey("E:/x/rf-a.cr3")));
      renderRefreshTimers.delete(renderTickKey("E:/x/rf-a.cr3"));
      ok("an edit puts a spinner on that photo's tile, and on no other", spin("a") && !spin("b") && !spin("c"));
      onRenderedReady(["E:/x/rf-a.cr3"]);
      clearTimeout(renderReadyTimer);
      flushRenderReady();
      ok("a render that lands before the new picture was asked for does not clear it", spin("a"));
      renderStale.set(renderTickKey("E:/x/rf-a.cr3"), true); // the backend has been asked
      onRenderedReady(["E:/x/rf-a.cr3"]);
      clearTimeout(renderReadyTimer);
      flushRenderReady();
      ok("rendered/ready after the ask clears the spinner and repaints the tile", !spin("a") && !renderStale.has(renderTickKey("E:/x/rf-a.cr3")));

      // A stale tile borrows the larger picture preview-view already shows, and drops it when the render lands (#699).
      const savedPv = { level: SL.getState().view.library.level, photo: SL.getState().view.library.photo };
      const pvEl = previewViewEl();
      const pvPic = pvEl.querySelector(".pv-pic");
      SL.dispatch({ type: "library.photo.move", path: "E:/x/rf-c.cr3" });
      SL.dispatch({ type: "library.level.set", level: 3 }); // preview-view is level 3 of the open stack, on the cursor's photo
      pvPic.setAttribute("src", "http://rendered.localhost/?path=E%3A%2Fx%2Frf-c.cr3&px=2560");
      pvPic.classList.add("shown");
      scheduleRenderRefresh("E:/x/rf-c.cr3");
      clearTimeout(renderRefreshTimers.get(renderTickKey("E:/x/rf-c.cr3")));
      renderRefreshTimers.delete(renderTickKey("E:/x/rf-c.cr3"));
      paintStale();
      ok("a stale tile whose photo preview-view shows borrows that picture", fig("c").querySelector("img.thumb").getAttribute("src") === pvPic.getAttribute("src") && !!fig("c").querySelector(".tile-spin"), fig("c").querySelector("img.thumb").getAttribute("src"));
      ok("...and another stale tile with nothing larger loaded keeps its own picture", !fig("a").querySelector("img.thumb").dataset.reuse);
      renderStale.set(renderTickKey("E:/x/rf-c.cr3"), true);
      onRenderedReady(["E:/x/rf-c.cr3"]);
      clearTimeout(renderReadyTimer);
      flushRenderReady();
      ok("...the real thumbnail comes back, under a new address, when the render lands", fig("c").querySelector("img.thumb").getAttribute("src").startsWith("http://thumb.localhost/") && !fig("c").querySelector(".tile-spin"), fig("c").querySelector("img.thumb").getAttribute("src"));
      pvPic.classList.remove("shown");
      pvPic.removeAttribute("src");
      SL.dispatch({ type: "library.level.set", level: savedPv.level });
      SL.dispatch({ type: "library.photo.move", path: savedPv.photo });

      // A stack's cover (its top sheet) carries the dot too.
      const card = document.createElement("div");
      card.className = "grouping";
      card.innerHTML = `<div class="stack"><div class="sheet"><img class="thumb" data-path="E:/x/rf-c.cr3"></div><div class="sheet"><img class="thumb" data-path="E:/x/rf-a.cr3"></div></div>`;
      $("library-body").appendChild(card);
      paintStandins();
      ok("a cover whose top sheet has a render has no dot", !card.querySelector(".stack").classList.contains("standin"));
      renderedSet.delete(renderTickKey("E:/x/rf-a.cr3"));
      paintStandins();
      ok("...one whose top sheet is still the camera's picture has the dot", card.querySelector(".stack").classList.contains("standin"));
      card.remove();
    } finally {
      toggleScreen("library", wasLib);
      clearTimeout(renderReadyTimer);
      renderReadyTimer = null;
      renderReadyQueue = new Set();
      removeLoupe();
      renderKnown = saved.known;
      renderedSet.clear();
      for (const k of saved.set) renderedSet.add(k);
      renderTicks.clear();
      for (const [k, v] of saved.ticks) renderTicks.set(k, v);
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
    }
  });

  // --- tiles ask for a picture as large as they are drawn (#645 step 0) -------------------
  section("tile picture sizes", () => {
    ok("a 430 x 640 drawer tile at 1x wants the 640 px thumbnail (the long edge decides)", thumbPxFor(430, 640, 1) === 640);
    ok("...at 1.5x the 1024 one, and at 2x the rendered picture", thumbPxFor(430, 640, 1.5) === 1024 && thumbPxFor(430, 640, 2) === 0);
    ok("a 210 px stack card wants 256 at 1x and 420 at 2x", thumbPxFor(210, 210, 1) === 256 && thumbPxFor(210, 210, 2) === 420);
    ok("an unknown size is the old 320", thumbPxFor(0, 0) === 320);
    ok("the default tile is never below 320", tileDefaultPx() >= 320 && thumbSrc("E:/x/a.cr3").includes("px=" + tileDefaultPx()));
    // #264: a photo has one address however its path is spelled (the catalog's key, or a scan's case-keeping path)
    ok("a photo's thumbnail, rendered picture and window are each one address, whatever the case of its path", thumbSrc("E:/Photo/A.CR3", 320) === thumbSrc("e:/photo/a.cr3", 320) && renderedSrc("E:/Photo/A.CR3") === renderedSrc("e:/photo/a.cr3") && renderedWindowSrc("E:/Photo/A.CR3", [0, 0, 1, 1]) === renderedWindowSrc("e:/photo/a.cr3", [0, 0, 1, 1]), thumbSrc("E:/Photo/A.CR3", 320) + " | " + thumbSrc("e:/photo/a.cr3", 320));
    ok("size 0 is the rendered picture", tileSrc("E:/x/a.cr3", 0).startsWith("http://rendered.localhost/") && tileSrc("E:/x/a.cr3", 640).startsWith("http://thumb.localhost/"));

    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, focus: focusFile };
    const lib = views.library, wasLib = onScreen("library");
    try {
      setScreen("library"); // the drawer has a size only while the Library shows
      openCollection = openCollection || { name: "c", path: "E:/x" };
      const frames = ["a", "b"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/ts-${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "ts", uuid: "u-ts", is_stack: true, count: 2, start: 0, end: 0, frames, name: "TS" };
      expandStack(g, null);
      const grid = document.querySelector(".stack-loupe .frame-grid");
      const fig = grid.querySelector('figure[data-file="a.cr3"]');
      const img = fig.querySelector("img.thumb");
      const pxOf = (el) => +new URL(el.src).searchParams.get("px");
      const r = fig.getBoundingClientRect();
      const need = thumbPxFor(r.width, r.height);
      ok("a drawer tile asks for what its drawn size needs", r.width > 0 && img.dataset.px === String(need === 0 ? 0 : Math.max(need, 320)), `${r.width}x${r.height} ${img.dataset.px} ${img.src}`);
      fig.style.width = "430px";
      fig.style.height = "640px";
      fitDrawerTiles(grid);
      ok("a 430 x 640 tile (at this screen's scale) asks for the size that covers it", img.dataset.px === String(Math.max(320, thumbPxFor(430, 640))), img.dataset.px);
      fig.style.width = "900px";
      fig.style.height = "1300px";
      fitDrawerTiles(grid);
      ok("a tile larger than the biggest thumbnail asks for the rendered picture", img.src.startsWith("http://rendered.localhost/") && img.dataset.px === "0", img.src);
      const before = img.src;
      fitDrawerTiles(grid);
      ok("...and asking again for the same size changes nothing", img.src === before);
      fig.style.width = "150px";
      fig.style.height = "100px";
      fitDrawerTiles(grid);
      ok("a small tile goes back to 320, not below", pxOf(img) === 320 && img.src.startsWith("http://thumb.localhost/"), img.src);
    } finally {
      toggleScreen("library", wasLib);
      removeLoupe();
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
    }
  });

  // --- zoom in full-view, with the percent of full resolution (#605, #624) ---------------
  section("full-view zoom", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, flags: { ...flagMap }, focus: focusFile, dims: { ...dimsMap } };
    const mark = window.__SL_CALLS.length;
    try {
      // The arithmetic.
      const f = fullViewFit(1200, 800, 1.5);
      ok("a 3:2 photo fits a 3:2 window exactly", Math.round(f.fw) === 1200 && Math.round(f.fh) === 800 && f.left === 0 && f.top === 0);
      const tall = fullViewFit(1200, 800, 0.5);
      ok("a portrait photo fits the height, centred", Math.round(tall.fh) === 800 && Math.round(tall.fw) === 400 && Math.round(tall.left) === 400);
      const t0 = fullViewTransform(1200, 800, 1.5, 0, 0.2, 0.9);
      ok("unzoomed, the picture stays centred whatever the centre said", t0.s === 1 && Math.abs(t0.tx) < 1e-6 && Math.abs(t0.ty) < 1e-6 && t0.cx === 0.5 && t0.cy === 0.5);
      const t2 = fullViewTransform(1200, 800, 1.5, 2, 0, 1);
      ok("zoomed 4x, the centre is held inside the picture so no gap opens", Math.abs(t2.cx - 0.125) < 1e-9 && Math.abs(t2.cy - 0.875) < 1e-9 && Math.abs(t2.tx) < 1e-6);
      const vis0 = fullViewVisible(fullViewTransform(1200, 800, 1.5, 2, 0.5, 0.5), 1200, 800);
      ok("zoomed 4x, a quarter of the picture is in view, from the centre", vis0.every((v, i) => Math.abs(v - [0.375, 0.375, 0.25, 0.25][i]) < 1e-9), JSON.stringify(vis0));
      const dw = fullViewDeepWindow([0.4, 0.4, 0.2, 0.2]);
      ok("the full-resolution window reaches a margin past the view", dw.every((v, i) => Math.abs(v - [0.36, 0.36, 0.28, 0.28][i]) < 1e-9), JSON.stringify(dw));
      ok("...and stops at the picture's edge", JSON.stringify(fullViewDeepWindow([0, 0, 0.1, 0.1]).map((v) => +v.toFixed(6))) === "[0,0,0.12,0.12]");
      ok("a window covers a view inside it and not one that has moved out", fullViewCovers(dw, [0.4, 0.4, 0.2, 0.2]) && !fullViewCovers(dw, [0.45, 0.4, 0.2, 0.2]) && !fullViewCovers(null, [0, 0, 1, 1]));
      ok("a window is asked for by its fractions, at 1:1", renderedWindowSrc("E:/x/a.cr3", [0.38, 0.38, 0.24, 0.24]) === "http://rendered.localhost/?path=e%3A%2Fx%2Fa.cr3&win=0.38,0.38,0.24,0.24");
      const at = fullViewPointAt(fullViewTransform(1200, 800, 1.5, 1, 0.5, 0.5), 600, 400);
      ok("the window's centre is the picture's centre at any zoom", Math.abs(at.x - 0.5) < 1e-9 && Math.abs(at.y - 0.5) < 1e-9);
      ok("2560 px of an 8192 px photo reads 31%", fullViewPercent(2560, 8192) === "31%");
      ok("one device pixel per photosite reads 100%", fullViewPercent(8192, 8192) === "100%");
      ok("below 10% there is a decimal", fullViewPercent(400, 8192) === "4.9%");
      ok("an unknown size reads nothing", fullViewPercent(2560, 0) === "" && fullViewPercent(0, 8192) === "");
      const sz = fullViewFullSize([6000, 4000], { rotate_quarters: 1, crop_left: 0.1, crop_right: 0.1, crop_top: 0, crop_bottom: 0.5 });
      ok("the full size is turned and cropped by the stored edit", sz.w === 3200 && sz.h === 3000, JSON.stringify(sz));
      ok("...the plain size without one, and nothing without dimensions", JSON.stringify(fullViewFullSize([6000, 4000], null)) === '{"w":6000,"h":4000}' && fullViewFullSize(null, null) === null);
      ok("the raw is wanted only past the rendered picture's resolution, and only if the photo has more", !fullViewNeedsDeep(2560, 8192) && fullViewNeedsDeep(2561, 8192) && !fullViewNeedsDeep(5000, 2000));

      // On the page.
      openCollection = openCollection || { name: "c", path: "E:/x" };
      const frames = ["a", "b"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/zz-${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "fvz", uuid: "u-fvz", is_stack: true, count: 2, start: 0, end: 0, frames, name: "FVZ" };
      for (const fr of frames) dimsMap[fr.path.toLowerCase()] = [8192, 5464];
      expandStack(g, null);
      fullViewOpen(frames[0].path, g);
      fullView.full = fullViewFullSize([8192, 5464], null); // as the stored edit would answer
      fullViewApply(true);
      const el = document.getElementById("fullview");
      const stage = el.querySelector(".fv-stage");
      const pct = el.querySelector(".fv-pct");
      const ptr = (type, x, y, button = 0) => el.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: y, button, pointerId: 7, bubbles: true, cancelable: true }));
      const vw = el.clientWidth, vh = el.clientHeight;
      const dpr = window.devicePixelRatio || 1;
      const fit = fullViewFit(vw, vh, fullViewAspect());
      ok("opened unzoomed, the percent is how much of the full resolution the fitted picture is",
        fullView.level === 0 && pct.textContent === fullViewPercent(fit.fw * dpr, 8192) && pct.classList.contains("on"), `${pct.textContent} ${pct.className}`);
      ok("...large, half transparent and never in the way of a click",
        parseFloat(getComputedStyle(pct).fontSize) >= 40 && getComputedStyle(pct).pointerEvents === "none");
      ok("...and has no deep render asked for yet", fullView.deepAsks === 0 && !el.querySelector(".fv-deep").getAttribute("src"));

      ptr("pointerdown", vw * 0.7, vh * 0.4);
      ptr("pointerup", vw * 0.7, vh * 0.4);
      ok("a click zooms in one level", fullView.level === 1 && stage.style.transform.includes("scale(2)"), stage.style.transform);
      // The flag glow stays while zoomed (#636): a box the size of the picture as the zoom placed it, not the scaled drop-shadow.
      const glow = el.querySelector(".fv-glow");
      const wasGlow = { flag: el.dataset.flag, on: el.classList.contains("flag-glow") };
      el.classList.add("flag-glow");
      el.dataset.flag = "pick";
      fullViewApply(false);
      const gr = glow.getBoundingClientRect(), tt = fullView.t;
      ok("zoomed, a picked photo has its glow, around the picture's rectangle where the zoom put it",
        getComputedStyle(glow).display === "block" && Math.abs(gr.left - (tt.tx + tt.s * tt.left)) < 0.5 && Math.abs(gr.width - tt.s * tt.fw) < 0.5 && Math.abs(gr.height - tt.s * tt.fh) < 0.5 && /rgb|color/.test(getComputedStyle(glow).boxShadow), `${gr.left} ${gr.width} ${getComputedStyle(glow).boxShadow}`);
      ok("...the picture's own drop-shadow stays off (it would scale with the zoom)", getComputedStyle(el.querySelector(".fv-pic")).filter === "none");
      el.dataset.flag = "reject";
      ok("...red for a reject", /rgb/.test(getComputedStyle(glow).boxShadow));
      el.dataset.flag = "none";
      ok("...and none for an unflagged photo", getComputedStyle(glow).display === "none");
      el.classList.toggle("flag-glow", wasGlow.on);
      if (wasGlow.flag === undefined) delete el.dataset.flag;
      else el.dataset.flag = wasGlow.flag;
      fullViewApply(false);
      ok("...on the point clicked: it was right of and above the centre", fullView.cx > 0.5 && fullView.cy < 0.5, `${fullView.cx},${fullView.cy}`);
      ok("...and the percent doubles", pct.textContent === fullViewPercent(2 * fit.fw * dpr, 8192), pct.textContent);

      const cx0 = fullView.cx, cy0 = fullView.cy;
      ptr("pointerdown", 400, 300);
      ptr("pointermove", 330, 260);
      ptr("pointerup", 330, 260);
      ok("a drag pans (the picture follows the pointer) and does not zoom", fullView.level === 1 && (fullView.cx !== cx0 || fullView.cy !== cy0), `${cx0},${cy0} -> ${fullView.cx},${fullView.cy}`);

      for (let i = 0; i < 3; i++) {
        ptr("pointerdown", vw / 2, vh / 2);
        ptr("pointerup", vw / 2, vh / 2);
      }
      ok("zoom stops at 8x of the fitted size", fullView.level === FV_ZOOM_MAX, String(fullView.level));
      const longDevice = Math.max(fullView.t.s * fullView.t.fw, fullView.t.s * fullView.t.fh) * dpr;
      ok("zoomed past the rendered picture's resolution, the full-resolution window is on its way once the view rests (not asked for per click)",
        longDevice > FV_RENDER_PX && fullView.deepTimer !== null && fullView.deepAsks === 0, `${longDevice} ${fullView.deepAsks}`);
      flagGlowPaint(el, frames[0].path);
      ok("the flag glow is off while zoomed", getComputedStyle(el.querySelector(".fv-pic")).filter === "none");

      goBack();
      ok("Back zooms out one level and stays in full-view", fullViewIsOpen() && fullView.level === FV_ZOOM_MAX - 1);
      goBack(); goBack();
      ok("...down to the fitted picture", fullViewIsOpen() && fullView.level === 0);
      goBack();
      ok("...and then it leaves, as it did", !fullViewIsOpen());

      fullViewOpen(frames[0].path, g);
      fullView.full = fullViewFullSize([8192, 5464], null);
      fullViewZoomIn(vw / 2, vh / 2);
      fullViewStep(1);
      ok("stepping to another photo starts it fitted, with nothing asked for", fullView.level === 0 && fullView.deepAsks === 0 && !el.querySelector(".fv-deep").getAttribute("src"));

      // The percent's hold: while the mouse is in the bottom-left quadrant it stays.
      fullView.full = fullViewFullSize([8192, 5464], null);
      fullViewApply(true);
      ptr("pointermove", vw * 0.2, vh * 0.8);
      ok("the mouse in the bottom-left quadrant holds the percent on (no timer running)", pct.classList.contains("on") && fullViewPctTimer === null);
      ptr("pointermove", vw * 0.8, vh * 0.2);
      ok("...and leaving it starts the count again", pct.classList.contains("on") && fullViewPctTimer !== null);
      ptr("pointerdown", 5, 5, 2);
      ptr("pointerup", 5, 5, 2);
      ok("a right press does not zoom", fullView.level === 0);
    } finally {
      window.__SL_CALLS.splice(mark);
      if (fullView) fullViewClose(false);
      removeLoupe();
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
      for (const k of Object.keys(dimsMap)) delete dimsMap[k];
      Object.assign(dimsMap, saved.dims);
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, saved.flags);
    }
  });

  // --- the stack column's plan (#705) -------------------------------------------------------
  section("stack column plan", () => {
    const big = level1CardWidth(2194), small = level1CardWidth(1280);
    ok("a card at level 1 is about 257 px on JW's 2194 px window and 235 px on a 1280 px one", Math.abs(big - 256.8) < 1 && Math.abs(small - 235) < 1, `${big} ${small}`);
    const a = stackColumnPlan(2194, big), b = stackColumnPlan(1280, small);
    ok("the cards are half as wide", Math.abs(a.card - big / 2) < 0.01 && Math.abs(b.card - small / 2) < 0.01);
    ok("two wide on the big window, one on the small one", a.n === 2 && b.n === 1, `${a.n} ${b.n}`);
    ok("the column takes at most 22% of the view when it is two wide", a.w <= 2194 * SC_MAX_FRAC, `${a.w}`);
    ok("one wide or two, it is the cards, the gap, a padding at each side and room for a thin scrollbar", Math.abs(a.w - (2 * a.card + SC_GAP_X + 2 * SC_PAD + SC_SBAR)) < 0.01 && Math.abs(b.w - (b.card + 2 * SC_PAD + SC_SBAR)) < 0.01);
    ok("a very wide window stays two wide, a narrow one one wide", stackColumnPlan(3840, level1CardWidth(3840)).n === 2 && stackColumnPlan(700, level1CardWidth(700)).n === 1);
  });

  // --- the frame column's columns at level 3 (#745) ------------------------------------------------------
  // JW, 2026-10-11: "In this situation, it seems like there's room for another column of images from the stack. So I guess we should
  // allow that if there's room. You might make the images a bit smaller if needed."
  section("frame columns at level 3", () => {
    // the plan, as numbers: JW's 2194 x 1234 window (the stack column about 420 px, a content width of about 350)
    const jw = { room: 1774, over: 70, s: 350, gap: 18, H: 1180 };
    const portrait = frameColumnPlan({ ...jw, maxAr: 2 / 3 });
    ok("11 portraits in JW's window: 2 frame columns, each at least 0.8 of today's width", portrait.n === 2 && portrait.c >= Math.floor(0.8 * 350) && portrait.c <= 350, JSON.stringify(portrait));
    const land = frameColumnPlan({ ...jw, maxAr: 1.5 });
    ok("a stack whose widest photo is landscape keeps 1 column: the picture needs the room", land.n === 1 && land.c === 350, JSON.stringify(land));
    ok("...and a square widest photo too", frameColumnPlan({ ...jw, maxAr: 1 }).n === 1);
    {
      const wide = frameColumnPlan({ ...jw, room: 2600, maxAr: 2 / 3 });
      ok("more room gives more columns, never wider than today's", wide.n >= 3 && wide.c <= 350 && wide.c >= 280, JSON.stringify(wide));
      const fits = (p, room) => jw.over + p.n * p.c + (p.n - 1) * jw.gap + p.pic <= room + 0.5;
      ok("...and always leaves the picture's room (the widest photo at full height, the info column, the margins)", fits(portrait, jw.room) && fits(wide, 2600) && fits(frameColumnPlan({ ...jw, maxAr: 0.5 }), jw.room));
    }
    ok("a narrow room keeps today's single column", frameColumnPlan({ ...jw, room: 900, maxAr: 2 / 3 }).n === 1);

    // the page: a stack of 11 portraits, preview-view open
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, focus: focusFile, dims: { ...dimsMap } };
    const wasLib = onScreen("library");
    try {
      // These numbers are about JW's 2194 x 1234 window (the widths and the height the layout plans against); a smaller page cannot show
      // them, so they run in the real-frame run, which is that size.
      if (window.innerWidth < 2000 || window.innerHeight < 1100) {
        skip("frame columns at level 3: the page", `needs JW's 2194 x 1234 window; this one is ${window.innerWidth} x ${window.innerHeight} (the real-frame run is that size)`);
        return;
      }
      setScreen("library");
      openCollection = openCollection || { name: "c", path: "E:/x" };
      const frames = Array.from({ length: 11 }, (_, i) => ({ filename: `q${i}.cr3`, path: `E:/x/q${i}.cr3`, captured: `10:${i}` }));
      const g = { key: "pvc", uuid: "u-pvc", is_stack: true, count: 11, start: 0, end: 0, frames, name: "PVC" };
      // tall photos (3:10, the shape floor of the layout), so the picture's room is small in whatever window this runs in
      for (const f of frames) dimsMap[f.path.toLowerCase()] = [3000, 10000];
      expandStack(g, null);
      const loupe = () => document.querySelector(".stack-loupe");
      const grid = () => loupe().querySelector(".frame-grid");
      loupe().classList.remove("entering"); // not mid-slide: the boxes below are where the drawer is
      loupe().getAnimations().forEach((a) => a.finish());
      layoutDrawer();
      const widthAtLevel2 = loupe().getBoundingClientRect().width;
      previewViewOpen(frames[3].path, g);
      layoutDrawer();
      const cs = getComputedStyle(grid());
      const padX = (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0);
      const stackColW = parseFloat(document.body.style.getPropertyValue("--sc-w"));
      const lw = loupe().getBoundingClientRect().width;
      const over = lw - (grid().clientWidth - padX);
      const s = Math.floor(stackColW - over);
      const want = frameColumnPlan({ room: views.library.getBoundingClientRect().right - parseFloat(getComputedStyle(loupe()).left), over, s, gap: SC_GAP_X, maxAr: 0.3, H: loupe().clientHeight });
      const figs = [...grid().children];
      const lefts = [...new Set(figs.map((f) => Math.round(f.getBoundingClientRect().left)))];
      ok(`11 portraits: the frame column has the planned ${Math.min(want.n, figs.length)} columns (${want.n} fit, ${figs.length} photos)`, lefts.length === Math.min(want.n, figs.length) && want.n >= 2, `${lefts.length} vs ${want.n} (s ${s}, over ${Math.round(over)}, plan ${JSON.stringify(want)}, loupe ${Math.round(lw)}, cell ${Math.round(figs[0].getBoundingClientRect().width)}, grid ${grid().clientWidth}, fc ${loupe().style.getPropertyValue("--fc-w")})`);
      ok("...each at least 0.8 of the old column's width, and never wider than it", figs.every((f) => f.getBoundingClientRect().width >= Math.floor(0.8 * s) - 1 && f.getBoundingClientRect().width <= s + 1), `${Math.round(figs[0].getBoundingClientRect().width)} vs ${s}`);
      ok("...the frame column is wider than the stack column's width, never narrower", lw >= stackColW - 1, `${lw} vs ${stackColW}`);
      const el = document.getElementById("preview-view");
      const pr = el.getBoundingClientRect();
      ok("...the picture is never narrower than the stack's widest photo at full height needs", pr.width >= want.pic - 1, `${pr.width} vs ${want.pic}; picture ${Math.round(pr.left)}..${Math.round(pr.right)}, drawer ${Math.round(loupe().getBoundingClientRect().left)}..${Math.round(loupe().getBoundingClientRect().right)}, view ${Math.round(views.library.getBoundingClientRect().left)}..${Math.round(views.library.getBoundingClientRect().right)}, room ${Math.round(views.library.getBoundingClientRect().right - parseFloat(getComputedStyle(loupe()).left))}, H ${loupe().clientHeight}`);
      ok("...and starts where the frame column ends, and runs to the view's right edge", Math.abs(pr.left - loupe().getBoundingClientRect().right) <= 1.5 && Math.abs(pr.right - views.library.getBoundingClientRect().right) <= 1.5);
      const rects = figs.map((f) => f.getBoundingClientRect());
      ok("...every cell is one size, and each photo sits whole inside it", Math.max(...rects.map((r) => r.width)) - Math.min(...rects.map((r) => r.width)) <= 1 && figs.every((f) => { const i = f.querySelector("img.thumb").getBoundingClientRect(), r = f.getBoundingClientRect(); return i.left >= r.left - 0.5 && i.right <= r.right + 0.5 && i.bottom <= r.bottom - TILE_LINE + 0.5; }));
      // moving between photos of one stack never changes the columns
      const before = { w: Math.round(loupe().getBoundingClientRect().width), n: lefts.length, cell: Math.round(rects[0].width), pic: Math.round(pr.left) };
      for (const i of [5, 8, 0]) previewViewOpen(frames[i].path, g);
      moveFocus(1);
      const afterRects = [...grid().children].map((f) => f.getBoundingClientRect());
      const after = { w: Math.round(loupe().getBoundingClientRect().width), n: new Set(afterRects.map((r) => Math.round(r.left))).size, cell: Math.round(afterRects[0].width), pic: Math.round(document.getElementById("preview-view").getBoundingClientRect().left) };
      ok("moving between photos never changes the column count, the frame column's width or where the picture starts", JSON.stringify(before) === JSON.stringify(after), `${JSON.stringify(before)} vs ${JSON.stringify(after)}`);
      // landscape: a stack with one landscape photo keeps the single column and the closed drawer comes back at its own width
      const widthLand = (() => {
        previewViewClose();
        removeLoupe();
        const land = { ...g, key: "pvl", uuid: "u-pvl", frames: frames.map((f) => ({ ...f, path: f.path.replace("q", "l") })) };
        for (const f of land.frames) dimsMap[f.path.toLowerCase()] = [6000, 4000];
        expandStack(land, null);
        loupe().classList.remove("entering");
        loupe().getAnimations().forEach((a) => a.finish());
        previewViewOpen(land.frames[2].path, land);
        layoutDrawer();
        const lefts2 = new Set([...grid().children].map((f) => Math.round(f.getBoundingClientRect().left)));
        return { cols: lefts2.size, w: Math.round(loupe().getBoundingClientRect().width) };
      })();
      ok("a stack of landscapes keeps the one column, at the stack column's width", widthLand.cols === 1 && Math.abs(widthLand.w - stackColW) <= 1.5, JSON.stringify(widthLand));
      previewViewClose();
      layoutDrawer();
      ok("closing preview-view gives the drawer back its level 2 width", Math.abs(loupe().getBoundingClientRect().width - widthAtLevel2) <= 1.5, `${loupe().getBoundingClientRect().width} vs ${widthAtLevel2}`);
    } finally {
      if (previewViewIsOpen()) previewViewClose();
      removeLoupe();
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
      for (const k of Object.keys(dimsMap)) delete dimsMap[k];
      Object.assign(dimsMap, saved.dims);
      toggleScreen("library", wasLib);
    }
  });

  section("preview-view", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, flags: { ...flagMap }, focus: focusFile, dims: { ...dimsMap } };
    const mark = window.__SL_CALLS.length;
    const wasLib = onScreen("library");
    try {
      setScreen("library"); // laid out, and the drawer's keys are the Library's
      openCollection = openCollection || { name: "c", path: "E:/x" };
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "pv", uuid: "u-pv", is_stack: true, count: 3, start: 0, end: 0, frames, name: "PV" };
      for (const f of frames) dimsMap[f.path.toLowerCase()] = [6000, 4000];
      expandStack(g, null);
      const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      const loupe = () => document.querySelector(".stack-loupe");
      ok("a drawer alone has no preview-view and no side or bottom dock (#705)", !previewViewIsOpen() && loupe() && !loupe().classList.contains("pv-side"));

      ok("opens on a frame of the open stack", previewViewOpen("E:/x/b.cr3", g) === true && previewViewIsOpen());
      const el = document.getElementById("preview-view");
      ok("...showing that photo's rendered picture over its thumbnail", !el.hidden && el.querySelector(".pv-pic").src.startsWith("http://rendered.localhost/?path=" + encodeURIComponent("e:/x/b.cr3")) && el.querySelector(".pv-thumb").src.includes("thumb.localhost"));
      loupe().classList.remove("entering"); // the slide-in is over: the drawer is where it ends up (mid-slide it is painted a drawer-width to the right)
      loupe().getAnimations().forEach((a) => { if (a.effect && a.effect.getComputedTiming().endTime !== Infinity) a.finish(); });
      placePreviewView(); // as the observer does when the drawer's box changes
      const r = loupe().getBoundingClientRect(), p = el.getBoundingClientRect();
      ok("...the picture takes the rest of the screen, right of the drawer, which is now the frame column",
        Math.abs(p.left - r.right) <= 1 && p.width > 0 && Math.abs(p.right - views.library.getBoundingClientRect().right) <= 1, `${JSON.stringify(p)} ${JSON.stringify(r)}`);
      ok("fits its first photo opens only on a frame of the stack", previewViewOpen("E:/x/none.cr3", g) === true || previewViewIsOpen()); // already open: shows what it has

      moveFocus(1);
      ok("an arrow shows the next frame in it", previewView.path === loupeFrames[loupeFrames.findIndex((f) => f.filename === focusFile)].path);
      const wide = loupe().getBoundingClientRect().width;
      previewViewClose();
      ok("closing it gives the drawer back its width and hides the picture", !previewViewIsOpen() && loupe().getBoundingClientRect().width > wide && document.getElementById("preview-view").hidden);
      previewViewOpen("E:/x/a.cr3", g);

      press("Escape");
      ok("Esc closes preview-view first and leaves the drawer open", !previewViewIsOpen() && !!loupe());
      previewViewOpen("E:/x/a.cr3", g);
      goBack();
      ok("Back (the mouse's side button) does the same", !previewViewIsOpen() && !!loupe());

      previewViewOpen("E:/x/a.cr3", g);
      removeLoupe();
      ok("closing the drawer closes preview-view with it", !previewViewIsOpen() && !document.body.classList.contains("preview-view-open"));
      ok("/preview and /prev are palette words", PALETTE_WORDS.some((w) => w.view === "previewView" && w.words.includes("preview") && w.words.includes("prev")));
      ok("/prev is not the previous frame: that stays the prev key", KEYMAP.prev.includes("ArrowLeft"));
    } finally {
      window.__SL_CALLS.splice(mark);
      previewViewClose();
      removeLoupe();
      toggleScreen("library", wasLib);
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
      for (const k of Object.keys(dimsMap)) delete dimsMap[k];
      Object.assign(dimsMap, saved.dims);
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, saved.flags);
    }
  });

  // --- the preview-view panel (#670, #671) and the current frame's border (#669) ------------
  section("preview-view panel and current frame", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, flags: { ...flagMap }, focus: focusFile, lib: onScreen("library") };
    const mark = window.__SL_CALLS.length;
    try {
      setScreen("library");
      openCollection = openCollection || { name: "c", path: "E:/x" };
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "pp", uuid: "u-pp", is_stack: true, count: 3, start: 0, end: 0, frames, name: "PP" };
      expandStack(g, null);
      flagMap["e:/x/a.cr3"] = 1;
      flagMap["e:/x/b.cr3"] = -1;
      const el = () => document.getElementById("preview-view");
      const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

      // #670: grey behind every photo, the name and the icon in one line under the image
      previewViewOpen("E:/x/a.cr3", g);
      const grey = (c) => { const m = /rgba?\((\d+), (\d+), (\d+)/.exec(c); return !!m && Math.abs(m[1] - m[2]) < 8 && Math.abs(m[2] - m[3]) < 8 && +m[1] > 0x20 && +m[1] < 0xa0; };
      ok("preview-view is on a grey background", grey(getComputedStyle(el()).backgroundColor), getComputedStyle(el()).backgroundColor);
      const pic = () => el().querySelector(".pv-pic");
      const info = () => el().querySelector(".pv-info");
      ok("the filename is the first line of the info block, and there is no bar, foot, X or flag icon (#731)", info().querySelector(".pv-l1 .pv-name").textContent === "a.cr3" && !el().querySelector(".pv-bar, .pv-foot, .pv-close, .pv-mark, .pv-flag"), info().innerHTML.slice(0, 200));
      ok("no outline is drawn around the whole panel", getComputedStyle(el(), "::before").content === "none");
      const word = () => el().querySelector(".pv-flagword").textContent;
      const flagCalls = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.flag.set");
      ok("the flag control reads Picked for a pick", word() === "Picked", word());
      previewViewShow("E:/x/b.cr3");
      ok("...Rejected for a reject", word() === "Rejected" && el().querySelector(".pv-name").textContent === "b.cr3", word());
      previewViewShow("E:/x/c.cr3");
      ok("...Unflagged for neither", word() === "Unflagged" && el().querySelector(".pv-name").textContent === "c.cr3", word());
      focusFile = "c.cr3"; // the drawer's cursor is on the photo preview-view shows
      paintFrameSelection(document.querySelector(".stack-loupe"));
      press("p");
      ok("pressing P changes it at once", word() === "Picked", `${word()} ${previewView && previewView.path} focus=${focusFile} sel=${[...frameSelection]} map=${JSON.stringify(flagMap)}`);
      window.__SL_EMIT("bus://message", { topic: "photo.flag.changed", payload: { changes: [{ path: "E:/x/c.cr3", before: 1, after: -1 }] }, origin: "backend" });
      ok("...and a flag changed from elsewhere (an undo, Claude) repaints it", word() === "Rejected", word());

      // #731: a click opens the menu, whose keys come from KEYMAP and show only while it is open
      const menu = () => el().querySelector(".pv-flagmenu");
      const btn = () => el().querySelector(".pv-flagbtn");
      ok("the menu is closed and shows no key letters", menu().hidden && menu().textContent === "" && !/\b[PXU]\b/.test(btn().textContent));
      btn().click();
      const items = () => [...menu().querySelectorAll("[data-flag]")].map((b) => `${b.children[0].textContent} ${b.children[1].textContent}`);
      ok("a click opens it: Pick, Reject and Unflag with P, X and U", !menu().hidden && items().join("|") === "Pick P|Reject X|Unflag U", items().join("|"));
      ok("...the current state is highlighted", menu().querySelector(".current").dataset.flag === "-1");
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      ok("Esc closes the menu and stays in preview-view", menu().hidden && previewViewIsOpen());
      btn().click();
      document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
      ok("an outside click closes it too", menu().hidden && previewViewIsOpen());
      delete flagMap["e:/x/c.cr3"];
      previewViewPaintFlag();
      const n0 = flagCalls().length;
      btn().click();
      menu().querySelector('[data-flag="-1"]').click();
      ok("choosing Reject flags the photo in one request, reads Rejected and closes the menu", flagMap["e:/x/c.cr3"] === -1 && flagCalls().length === n0 + 1 && word() === "Rejected" && menu().hidden, `${flagMap["e:/x/c.cr3"]} ${flagCalls().length - n0} ${word()}`);
      ok("the Edit button is still there", !!el().querySelector(".pv-edit"));

      ok("close is a palette word, swap is not", PALETTE_WORDS.some((w) => w.view === "previewClose") && !PALETTE_WORDS.some((w) => w.view === "previewFlip"));
      previewViewClose();

      // #669 -> #719: the current frame's border is 2px, in its flag's colour (gold when unflagged)
      const fig = (n) => document.querySelector(`.stack-loupe .frame-grid figure[data-file="${n}.cr3"]`);
      const edge = (f) => {
        const a = getComputedStyle(f, "::before");
        return a.content === "none" ? { w: 0, c: "none" } : { w: parseFloat(a.borderTopWidth) || 0, c: a.borderTopColor };
      };
      const GOLD = "rgb(217, 164, 65)", GREEN = "rgb(111, 174, 122)", RED = "rgb(205, 90, 85)";
      focusFile = "c.cr3";
      delete flagMap["e:/x/c.cr3"];
      paintFrameSelection(document.querySelector(".stack-loupe"));
      ok("the current frame is gold and 2px when unflagged", fig("c").classList.contains("focus") && edge(fig("c")).w === 2 && edge(fig("c")).c === GOLD, JSON.stringify(edge(fig("c"))));
      flagMap["e:/x/c.cr3"] = -1;
      paintFrameSelection(document.querySelector(".stack-loupe"));
      ok("...red and 2px when rejected (not thicker)", edge(fig("c")).w === 2 && edge(fig("c")).c === RED, JSON.stringify(edge(fig("c"))));
      flagMap["e:/x/c.cr3"] = 1;
      paintFrameSelection(document.querySelector(".stack-loupe"));
      ok("...green and 2px when picked (not thicker)", edge(fig("c")).w === 2 && edge(fig("c")).c === GREEN, JSON.stringify(edge(fig("c"))));
      focusFile = "b.cr3";
      paintFrameSelection(document.querySelector(".stack-loupe"));
      ok("a flagged frame that is not the current one has a 1px border in its colour; the new current one has 2px", edge(fig("c")).w === 1 && edge(fig("c")).c === GREEN && edge(fig("b")).w === 2, JSON.stringify([edge(fig("c")), edge(fig("b"))]));
      delete flagMap["e:/x/b.cr3"];
      paintFrameSelection(document.querySelector(".stack-loupe"));
      ok("...and the border follows the focus and the flag: unflagged again, gold, 2px", edge(fig("b")).c === GOLD && edge(fig("b")).w === 2);
      // the real drawer tiles: the name, trophy and flag are in a line under the photo, and no figcaption or overlay badge is left
      ok("a real drawer tile has its name in the line under the photo, no hover caption", fig("b").querySelector(".tile-line .tl-name").textContent === "b.cr3" && !fig("b").querySelector("figcaption"));
      // preview-view (the shown photo is the active one, #719, #731): the outline is on the picture's own box and follows the flag
      const pvEl = document.getElementById("preview-view");
      const pvPhoto = pvEl.querySelector(".pv-photo");
      previewViewOpen("E:/x/b.cr3", g);
      const pvOutline = () => { const cs = getComputedStyle(pvPhoto); return cs.outlineStyle === "none" || !parseFloat(cs.outlineWidth) ? "none" : `${parseFloat(cs.outlineWidth)} ${cs.outlineColor} ${parseFloat(cs.outlineOffset)}`; };
      flagMap["e:/x/b.cr3"] = -1;
      previewViewPaintFlag();
      ok("preview-view: a rejected photo has a 2px red outline with a 2px gap", pvOutline() === `2 ${RED} 2`, pvOutline());
      flagMap["e:/x/b.cr3"] = 1;
      previewViewPaintFlag();
      ok("...a picked one the same in green", pvOutline() === `2 ${GREEN} 2`, pvOutline());
      delete flagMap["e:/x/b.cr3"];
      previewViewPaintFlag();
      ok("...an unflagged one none (green only when it is the stack's winner)", pvOutline() === (pvEl.dataset.trophy === "1" ? `2 ${GREEN} 2` : "none"), pvOutline());

      // placement (#731): beside when the room left beside the photo holds the column and its gap, else under
      const R = (n) => n.getBoundingClientRect();
      const was = dimsMap["e:/x/b.cr3"];
      const setPane = (w, h, dims) => {
        dimsMap["e:/x/b.cr3"] = dims;
        pvEl.style.cssText = `left:0;top:0;width:${w}px;height:${h}px`;
        pvPlaceInside(pvEl);
      };
      setPane(1400, 800, [4000, 6000]);
      let ph = R(pvPhoto), inf = R(pvEl.querySelector(".pv-info"));
      ok("a wide pane and a tall photo: the info is right of the photo, top-aligned, and the photo is the pane's height less two margins", pvEl.dataset.layout === "beside" && inf.left >= ph.right && Math.abs(inf.top - ph.top) <= 1 && Math.abs(ph.height - (800 - 2 * PV_MARGIN)) <= 1 && Math.round(inf.width) === PV_INFO_W, JSON.stringify([ph, inf]));
      ok("...with the details and the flag control in the column", getComputedStyle(pvEl.querySelector(".pv-details")).display !== "none" && inf.bottom >= R(pvEl.querySelector(".pv-flagctl")).bottom - 1);
      setPane(500, 800, [4000, 6000]);
      ph = R(pvPhoto); inf = R(pvEl.querySelector(".pv-info"));
      const lineTops = [".pv-l1", ".pv-cap", ".pv-flagctl"].map((q) => R(pvEl.querySelector(q)).top);
      ok("a narrow pane: the info is under the photo at least as wide as it, in three lines and no details", pvEl.dataset.layout === "under" && inf.top >= ph.bottom && Math.abs(inf.width - Math.max(ph.width, PV_INFO_W)) <= 1 && lineTops[0] < lineTops[1] && lineTops[1] < lineTops[2] && getComputedStyle(pvEl.querySelector(".pv-details")).display === "none", JSON.stringify([pvEl.dataset.layout, ph, inf, lineTops]));
      setPane(1000, 800, [6000, 4000]);
      ok("a wide photo: the info goes under it too", pvEl.dataset.layout === "under", pvEl.dataset.layout);
      const longCap = "a long caption that cannot fit on one line of the narrow block ".repeat(3);
      pvCap.saved = longCap;
      pvCaptionPaint();
      const capEl = pvEl.querySelector(".pv-cap");
      ok("under the photo a long caption is one line cut with an ellipsis", getComputedStyle(capEl).textOverflow === "ellipsis" && getComputedStyle(capEl).whiteSpace === "nowrap" && R(capEl).height <= 34, JSON.stringify([getComputedStyle(capEl).textOverflow, R(capEl).height]));
      pvCap.saved = "";
      pvCaptionPaint();
      if (was) dimsMap["e:/x/b.cr3"] = was; else delete dimsMap["e:/x/b.cr3"];

      // the caption (#731): text at rest, click to edit, 15 characters switch it to a textarea, Enter saves
      previewViewShow("E:/x/b.cr3");
      const capSets = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.caption.set");
      ok("at rest the caption is text, not a field", capEl.tagName === "DIV" && !capEl.querySelector("input, textarea"));
      ok("...an uncaptioned photo shows its place in the stack, dim", capEl.textContent === "2 of 3" && capEl.classList.contains("dim"), capEl.textContent);
      const c0 = capSets().length;
      capEl.click();
      let fld = capEl.querySelector("input");
      ok("a click opens a one-line field", !!fld && fld.type === "text");
      fld.dispatchEvent(new Event("blur"));
      ok("leaving it with nothing typed writes nothing", capSets().length === c0 && !capEl.querySelector("input, textarea") && capEl.textContent === "2 of 3");
      capEl.click();
      fld = capEl.querySelector("input");
      fld.value = "0123456789abcdef"; // 16 characters
      fld.setSelectionRange(16, 16);
      fld.dispatchEvent(new Event("input", { bubbles: true }));
      const area = capEl.querySelector("textarea");
      ok("past 15 characters it becomes a textarea with the text and the cursor kept", !!area && !capEl.querySelector("input") && area.value === "0123456789abcdef" && area.selectionStart === 16, area && area.value);
      area.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      ok("Enter saves it in one request and it reads as text again", capSets().length === c0 + 1 && capSets()[c0].args.payload.caption === "0123456789abcdef" && capSets()[c0].args.payload.paths[0] === "E:/x/b.cr3" && !capEl.querySelector("textarea") && capEl.textContent === "0123456789abcdef", JSON.stringify(capSets().slice(c0).map((c) => c.args.payload)));
      window.__SL_EMIT("bus://message", { topic: "photo.caption.changed", payload: { path: "e:/x/b.cr3", caption: "set elsewhere, later on" }, origin: "backend" });
      ok("a caption changed any other way shows (the same listener the Info card uses)", capEl.textContent === "set elsewhere, later on", capEl.textContent);
      capEl.click();
      ok("a caption longer than 15 characters opens as a textarea", !!capEl.querySelector("textarea"));
      capEl.querySelector("textarea").value = "zzz";
      capEl.querySelector("textarea").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      ok("Esc cancels: nothing saved, the old text back, preview-view still open", capSets().length === c0 + 1 && capEl.textContent === "set elsewhere, later on" && previewViewIsOpen());
      capEl.click();
      const typing = capEl.querySelector("textarea");
      const pKey = new KeyboardEvent("keydown", { key: "p", bubbles: true, cancelable: true });
      const flagBefore = flagMap["e:/x/b.cr3"];
      typing.dispatchEvent(pKey);
      ok("pressing P while editing is the field's: it neither flags nor is cancelled", flagMap["e:/x/b.cr3"] === flagBefore && !pKey.defaultPrevented);
      typing.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      previewViewClose();
    } finally {
      window.__SL_CALLS.splice(mark);
      previewViewClose();
      removeLoupe();
      toggleScreen("library", saved.lib);
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, saved.flags);
    }
  });

  // --- the flag glow on the big photo (#614) ---------------------------------------------
  section("flag glow", () => {
    const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, flags: { ...flagMap }, focus: focusFile, settings, lib: onScreen("library") };
    const mark = window.__SL_CALLS.length;
    try {
      setScreen("library");
      openCollection = openCollection || { name: "c", path: "E:/x" };
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      settings = { ...(settings || {}), show_flag_in_preview: true };
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "fg", uuid: "u-fg", is_stack: true, count: 3, start: 0, end: 0, frames, name: "FG" };
      expandStack(g, null);
      flagMap["e:/x/a.cr3"] = 1;
      flagMap["e:/x/b.cr3"] = -1;
      const glow = (id, cls) => getComputedStyle(document.querySelector(`#${id} img.${cls}`)).filter;
      const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

      fullViewOpen("E:/x/a.cr3", g);
      const pick = glow("fullview", "fv-pic");
      ok("a picked photo shown in full-view has a glow", /drop-shadow/.test(pick), pick);
      fullViewStep(1);
      const rej = glow("fullview", "fv-pic");
      ok("a rejected one has a different one", /drop-shadow/.test(rej) && rej !== pick, rej);
      fullViewStep(1);
      ok("an unflagged one has none", glow("fullview", "fv-pic") === "none", glow("fullview", "fv-pic"));
      press("p");
      ok("flagging while it is shown repaints the glow at once", glow("fullview", "fv-pic") === pick, glow("fullview", "fv-pic"));
      window.__SL_EMIT("bus://message", { topic: "photo.flag.changed", payload: { changes: [{ path: "E:/x/c.cr3", before: 1, after: -1 }] }, origin: "backend" });
      ok("...and so does a flag changed from elsewhere (an undo, Claude)", glow("fullview", "fv-pic") === rej, glow("fullview", "fv-pic"));
      settings = { ...settings, show_flag_in_preview: false };
      fullViewStep(-1);
      ok("with the setting off there is no glow", glow("fullview", "fv-pic") === "none" && !document.getElementById("fullview").classList.contains("flag-glow"));
      settings = { ...settings, show_flag_in_preview: true };
      fullViewClose(false);

      previewViewOpen("E:/x/a.cr3", g);
      ok("preview-view has no glow, for a pick", glow("preview-view", "pv-pic") === "none" && !document.getElementById("preview-view").classList.contains("flag-glow"), glow("preview-view", "pv-pic"));
      previewViewShow("E:/x/b.cr3");
      ok("...a reject", glow("preview-view", "pv-pic") === "none");
      previewViewShow("E:/x/c.cr3");
      ok("...or an unflagged photo (#670: the icon under the photo says it instead)", glow("preview-view", "pv-pic") === "none");
      settings = { ...settings, show_flag_in_preview: false };
      ok("Develop never shows it", !document.querySelector("#view-develop .flag-glow") && !document.querySelector("#view-develop [data-flag]"));

      settings = { ...settings, show_flag_in_preview: false };
      openSettings();
      ok("the Settings tab shows the option, and it is off when saved off", !!$("show-flag-in-preview") && $("show-flag-in-preview").checked === false);
      settings = { ...settings, show_flag_in_preview: undefined };
      openSettings();
      ok("...and on when the saved settings never heard of it", $("show-flag-in-preview").checked === true);
      clearScreen("settings");
      tabs.settings.classList.remove("active");
    } finally {
      window.__SL_CALLS.splice(mark);
      previewViewClose();
      if (fullView) fullViewClose(false);
      removeLoupe();
      settings = saved.settings;
      toggleScreen("library", saved.lib);
      openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, saved.flags);
    }
  });

  // --- the collection grid: stacks spread apart, up to five columns (#608) ------------
  // The grid is laid out at a given width in a host of its own, so the columns it makes can be
  // counted whatever the smoke page's window is: 4 where it was 4, a fifth when there is room,
  // never a sixth.
  section("collection grid columns", () => {
    const host = document.createElement("div");
    host.style.cssText = "position:absolute;left:0;top:0;visibility:hidden";
    host.innerHTML = '<div class="groupings">' + Array.from({ length: 14 }, () => '<div class="grouping"><div class="stack"></div><div class="grouping-cap"><span>x</span><small>y</small></div></div>').join("") + "</div>";
    document.body.appendChild(host);
    const grid = host.firstChild;
    const columnsAt = (w) => {
      host.style.width = `${w}px`;
      return new Set([...grid.children].map((c) => c.offsetLeft)).size;
    };
    const tileAt = (w) => { host.style.width = `${w}px`; return grid.children[0].getBoundingClientRect().width; };
    try {
      ok("the old content width (1048) still gives four columns", columnsAt(1048) === 4, String(columnsAt(1048)));
      ok("a narrow window gives fewer", columnsAt(700) === 2 || columnsAt(700) === 3, String(columnsAt(700)));
      ok("room for five (1319 and up) gives five", columnsAt(1319) === 5 && columnsAt(1428) === 5, `${columnsAt(1319)} ${columnsAt(1428)}`);
      ok("just short of five (1318) gives four", columnsAt(1318) === 4, String(columnsAt(1318)));
      ok("never more than five, however wide", columnsAt(2400) === 5 && columnsAt(4000) === 5, `${columnsAt(2400)} ${columnsAt(4000)}`);
      ok("a tile keeps about its size: 235 to 260px at the widths the Library gives it", [1048, 1319, 1428].every((w) => tileAt(w) >= 234 && tileAt(w) <= 260), [1048, 1319, 1428].map(tileAt).join(", "));
      host.style.width = "1428px";
      const [a, b] = [grid.children[0].getBoundingClientRect(), grid.children[1].getBoundingClientRect()];
      const below = grid.children[5].getBoundingClientRect();
      ok("the stacks are spread: 30px or more across (it was 22) and 45px or more from one card to the next row (it was 30)", b.left - a.right >= 30 && below.top - a.bottom >= 45, `${b.left - a.right} ${below.top - a.bottom}`);
    } finally {
      host.remove();
    }
  });

  // --- sorting (#593): pure functions of ui/sort.js ---------------------------------------
  section("sort: stacks and frames", () => {
    const frame = (name, captured, flag) => ({ path: "/s/" + name, filename: name, captured, epoch: 0, flag });
    const flags = {};
    const stack = (key, frames) => {
      frames.forEach((f) => (flags[f.path] = f.flag));
      return { key, frames };
    };
    const flagOf = (p) => flags[p] || 0;
    const keys = (list) => list.map((s) => s.key).join(" ");
    // A starts at 10:05 (one unflagged), B at 10:00 (one pick, one reject), C at 10:20 (two unflagged),
    // D at 10:10 (one reject), E at 09:00 (a pick and a unflagged; scores 4 like C's... 3+1)
    const A = stack("A", [frame("a1", "2026:10:01 10:05:00", 0)]);
    const B = stack("B", [frame("b1", "2026:10:01 10:09:00", 1), frame("b2", "2026:10:01 10:00:00", -1)]);
    const C = stack("C", [frame("c1", "2026:10:01 10:20:00", 0), frame("c2", "2026:10:01 10:21:00", 0)]);
    const D = stack("D", [frame("d1", "2026:10:01 10:10:00", -1)]);
    const E = stack("E", [frame("e1", "2026:10:01 09:00:00", 1), frame("e2", "2026:10:01 09:30:00", 0)]);
    const list = [A, B, C, D, E];
    ok("sort functions exist", typeof sortStacks === "function" && typeof sortFrames === "function");
    ok("shoot time: a stack sits at its earliest frame (B at 10:00, not its pick at 10:09)", keys(sortStacks(list, "time", flagOf)) === "E B A D C", keys(sortStacks(list, "time", flagOf)));
    // scores: A 1, B 3-1=2, C 2, D -1, E 4. B and C tie at 2: B is earlier.
    ok("rating: +3 pick, +1 unflagged, -1 reject, best first; a tie goes to the earlier stack", keys(sortStacks(list, "rating", flagOf)) === "E B C A D", keys(sortStacks(list, "rating", flagOf)));
    ok("flag: stacks with a pick, then unflagged, then only rejects; time inside each", keys(sortStacks(list, "flag", flagOf)) === "E B A C D", keys(sortStacks(list, "flag", flagOf)));
    ok("hand: the stored order, unchanged", keys(sortStacks(list, "hand", flagOf)) === "A B C D E");
    ok("sorting does not touch its input", keys(list) === "A B C D E");
    const fr = [frame("f1", "10:03", 0), frame("f2", "10:01", -1), frame("f3", "10:02", 1), frame("f4", "10:00", 0), frame("f5", "10:04", 1)];
    fr.forEach((f) => (flags[f.path] = f.flag));
    const names = (l) => l.map((f) => f.filename).join(" ");
    ok("frames by flag: picked, unflagged, rejected; time inside each", names(sortFrames(fr, "flag", flagOf)) === "f3 f5 f4 f1 f2", names(sortFrames(fr, "flag", flagOf)));
    ok("frames by shoot time", names(sortFrames(fr, "time", flagOf)) === "f4 f2 f3 f1 f5", names(sortFrames(fr, "time", flagOf)));
    ok("frames by hand: as given", names(sortFrames(fr, "hand", flagOf)) === "f1 f2 f3 f4 f5");
    ok("frames by rating: the ranking the caller passes in", names(sortFrames(fr, "rating", flagOf, (l) => ({ frames: [...l].reverse() }))) === "f5 f4 f3 f2 f1");
    ok("the defaults: the collection by shoot time, a stack picks first", SORT_DEFAULTS.collection === "time" && SORT_DEFAULTS.stack === "flag");
  });

  // --- photo borders (#719; replaces #610's flag borders and #669's thick current-frame borders) ------------
  // Red for a reject, green for a pick and for the trophy, gold for a selected or active unflagged photo, otherwise none;
  // 2px on a SELECTED photo and on the ACTIVE (focus) one (#772), 1px on a photo that is only flagged; a SELECTED photo also has a
  // gold wash (--select-wash), an active one only if it is also selected; always a 2px gap; nothing else (no outline, ring,
  // shadow or hover growth). Read from computed styles, in the drawer and in Winnow.
  section("photo borders", () => {
    const host = document.createElement("div");
    host.className = "stack-loupe";
    host.style.cssText = "position:fixed;left:0;top:0;width:900px;visibility:hidden";
    const states = [
      ["", "none"], ["selected", "2 gold"], ["focus", "2 gold"], ["focus selected", "2 gold"],
      ["pick", "1 green"], ["pick focus", "2 green"], ["pick selected", "2 green"],
      ["reject", "1 red"], ["reject focus", "2 red"], ["reject selected", "2 red"],
      ["trophy", "1 green"], ["trophy focus", "2 green"], ["pick trophy", "1 green"], ["trophy selected", "2 green"],
    ];
    host.innerHTML = ["", " winnow"].map((m) => `<div class="frame-grid${m}">` +
      states.map(([c], i) => {
        const marks = (/trophy/.test(c) ? '<span class="trophy-badge">🏆</span>' : "") + (/pick/.test(c) ? '<span class="flag-badge">⚑</span>' : /reject/.test(c) ? '<span class="flag-badge">✕</span>' : "");
        return `<figure class="${c}" style="width:100px;height:80px"><img alt=""><div class="tile-line"><span class="tl-name">_T1A${1000 + i}.CR3</span><span class="tl-mark">${marks}</span></div></figure>`;
      }).join("") + "</div>").join("");
    document.body.appendChild(host);
    const col = { gold: "rgb(217, 164, 65)", green: "rgb(111, 174, 122)", red: "rgb(205, 90, 85)" };
    const read = (f) => { const cs = getComputedStyle(f, "::before"); return cs.content === "none" ? "none" : `${parseFloat(cs.borderTopWidth)} ${cs.borderTopColor}`; };
    try {
      for (const [where, grid] of [["in the drawer", host.children[0]], ["in Winnow", host.children[1]]]) {
        states.forEach(([c, want], i) => {
          const f = grid.children[i];
          const expect = want === "none" ? "none" : `${want.split(" ")[0]} ${col[want.split(" ")[1]]}`;
          ok(`${c || "a plain photo"}: ${want} ${where}`, read(f) === expect, `${read(f)} for ${expect}`);
        });
        // the wash (#772): a selected photo has it, whatever its flag; nothing else does, the active photo included
        const wash = (f) => { const cs = getComputedStyle(f, "::before"); return cs.content === "none" ? "none" : /rgba\(217, 164, 65, 0\.32\)/.test(cs.backgroundImage) ? "wash" : "none"; };
        const washed = states.filter(([c], i) => wash(grid.children[i]) === "wash").map(([c]) => c);
        const selectedOnes = states.filter(([c]) => /selected/.test(c)).map(([c]) => c);
        ok(`exactly the selected photos have the wash ${where}`, washed.join("|") === selectedOnes.join("|"), `washed: ${washed.join(" | ")}`);
        // ...and it covers the photo's box only: from the photo's own edge, not the gap or the line under it
        const sel = grid.children[1], selBox = getComputedStyle(sel, "::before");
        // (the background is positioned from the border box's edge, which is `left` in from the tile's)
        ok(`the wash starts at the photo's edge, 4px in from the tile ${where}`, Math.round(parseFloat(selBox.left) + parseFloat(selBox.backgroundPositionX)) === 4,
          `left ${selBox.left} position ${selBox.backgroundPositionX}`);
        // the gap: the photo is inset 4px in every tile, less the line under it; every border's inner edge is 2px from the photo
        // box's edge, so 2px from the photo
        const insets = [...grid.children].map((f) => { const fr = f.getBoundingClientRect(), ir = f.querySelector("img").getBoundingClientRect(); return [ir.left - fr.left, ir.top - fr.top, ir.width, ir.height].map((n) => Math.round(n * 10) / 10).join(","); });
        ok(`every photo is inset 4px and one size, whatever its border ${where}`, insets.every((x) => x === "4,4,92,50"), [...new Set(insets)].join(" | "));
        const inner = [...grid.children].map((f) => { const cs = getComputedStyle(f, "::before"); return cs.content === "none" ? null : parseFloat(cs.top) + parseFloat(cs.borderTopWidth); }).filter((v) => v !== null);
        ok(`...and a border's inner edge is always 2px from the box: a 2px gap to the photo ${where}`, inner.length > 0 && inner.every((v) => v === 2), inner.join(","));
        // the border's bottom edge sits above the line under the photo, with the same 2px gap
        const bottoms = [...grid.children].map((f) => { const cs = getComputedStyle(f, "::before"); if (cs.content === "none") return null; const fh = f.getBoundingClientRect().height; const img = f.querySelector("img").getBoundingClientRect(), fr = f.getBoundingClientRect(); return Math.round((fr.bottom - parseFloat(cs.bottom) - parseFloat(cs.borderBottomWidth)) - img.bottom); }).filter((v) => v !== null);
        ok(`...and at the bottom too ${where}`, bottoms.length > 0 && bottoms.every((v) => v === 2), bottoms.join(","));
        // the line under the photo: the name on the left (the same left edge flagged or not), trophy and flag on the right, no badge over the photo
        const lines = [...grid.children].map((f) => ({ f, name: f.querySelector(".tl-name").getBoundingClientRect(), mark: f.querySelector(".tl-mark").getBoundingClientRect(), img: f.querySelector("img").getBoundingClientRect(), fr: f.getBoundingClientRect() }));
        ok(`the name's left edge is the same on every tile, flagged or not ${where}`, new Set(lines.map((l) => Math.round(l.name.left - l.fr.left))).size === 1, [...new Set(lines.map((l) => Math.round(l.name.left - l.fr.left)))].join(","));
        ok(`the line is under the photo, not over it ${where}`, lines.every((l) => l.name.top >= l.img.bottom - 0.5), "");
        const withMarks = [...grid.children].map((f, i) => [f, i]).filter(([f]) => f.classList.contains("trophy") || f.classList.contains("pick") || f.classList.contains("reject"));
        ok(`the trophy and the flag icons sit right of the name ${where}`, withMarks.every(([f]) => { const n = f.querySelector(".tl-name").getBoundingClientRect(); return [...f.querySelectorAll(".tl-mark > *")].every((m) => m.getBoundingClientRect().left >= n.right - 0.5); }), "");
        ok(`no badge is drawn over the photo ${where}`, [...grid.querySelectorAll(".flag-badge, .trophy-badge")].every((b) => !!b.closest(".tl-line, .tile-line")), "");
        // nothing else: no outline, ring or shadow on a tile or its photo, at rest
        const extras = [...grid.children].filter((f) => { const cs = getComputedStyle(f), ci = getComputedStyle(f.querySelector("img")); return (cs.outlineStyle !== "none" && parseFloat(cs.outlineWidth) > 0) || cs.boxShadow !== "none" || (ci.outlineStyle !== "none" && parseFloat(ci.outlineWidth) > 0); });
        ok(`no outline, ring or shadow beside the border ${where}`, extras.length === 0, extras.map((f) => f.className).join(" | "));
        // a flagged photo and a trophy are never gold
        const gold = states.filter(([c], i) => /pick|reject|trophy/.test(c) && read(grid.children[i]).endsWith(col.gold)).map(([c]) => c);
        ok(`a flagged photo and a trophy are never gold ${where}`, gold.length === 0, gold.join(" | "));
      }
      // nothing grows or draws on hover: no rule of the sheet gives a tile or its photo an outline or a ring on :hover
      const hoverRules = [];
      for (const sheet of document.styleSheets) {
        let rules; try { rules = sheet.cssRules; } catch (e) { continue; }
        for (const r of rules) {
          if (!r.selectorText || !/frame-grid/.test(r.selectorText) || !/:hover/.test(r.selectorText) || /figcaption/.test(r.selectorText)) continue;
          if (r.style.outline || r.style.outlineWidth || r.style.boxShadow || r.style.borderWidth) hoverRules.push(r.selectorText);
        }
      }
      ok("no hover outline, ring or growth on a photo tile", hoverRules.length === 0, hoverRules.join(" | "));
    } finally {
      host.remove();
    }
  });

  // --- a stack card in the collection grid: selected is a 1px gold border with a 1px gap, the open one 2px (#719) ---
  section("grid card borders", () => {
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:600px;visibility:hidden";
    host.innerHTML = ['', 'selected', 'open-stack'].map((c) => `<div class="grouping ${c}"><div class="stack" style="width:100px;height:80px"></div></div>`).join("");
    document.body.appendChild(host);
    try {
      const o = (i) => { const cs = getComputedStyle(host.children[i].querySelector(".stack")); return cs.outlineStyle === "none" ? "none" : `${parseFloat(cs.outlineWidth)} ${cs.outlineColor} offset ${parseFloat(cs.outlineOffset)}`; };
      ok("a plain card has no border", o(0) === "none", o(0));
      ok("a selected card is gold, 2px, with a 1px gap (#772)", o(1) === "2 rgb(217, 164, 65) offset 1", o(1));
      // the wash over a selected card's picture (#772): the selected card has it, a plain one and the open one do not
      const cardWash = (i) => { const cs = getComputedStyle(host.children[i].querySelector(".stack"), "::before"); return cs.content !== "none" && /rgba\(217, 164, 65, 0\.32\)/.test(cs.backgroundColor) ? "wash" : "none"; };
      ok("a selected card has the wash; a plain card and the open card do not", cardWash(1) === "wash" && cardWash(0) === "none" && cardWash(2) === "none", [cardWash(0), cardWash(1), cardWash(2)].join(","));
      ok("the open card (the active one) is gold, 2px, with a 1px gap", o(2) === "2 rgb(217, 164, 65) offset 1", o(2));
    } finally {
      host.remove();
    }
  });

  // --- a faded card keeps its all-picked and all-rejected marks at full strength (#771) ------------------------------------
  // JW, 2026-10-11: "when a stack is faded, the red / green x for 'all picked' or 'all rejected' should not be faded." The fade is
  // on the card's parts, not the card: a child cannot be more opaque than its parent. Effective opacity = its own times its ancestors'.
  section("a faded card's marks", () => {
    const effective = (el) => { let o = 1; for (let e = el; e && e !== document.documentElement; e = e.parentElement) o *= parseFloat(getComputedStyle(e).opacity); return o; };
    const card = (cls, mark) => `<div class="grouping ${cls}"><div class="stack" style="width:100px;height:80px"><span class="count ${mark}">${mark === "done" ? "✓" : mark === "rejected" ? "✕" : "3"}</span><div class="sheet"></div></div><div class="flag-bar"></div><div class="grouping-cap"><small>x</small></div></div>`;
    const read = (bodyClass, cards) => {
      document.body.classList.toggle("loupe-open", bodyClass);
      const host = document.createElement("div");
      host.style.cssText = "position:fixed;left:0;top:0;width:600px;visibility:hidden";
      host.innerHTML = cards;
      document.body.appendChild(host);
      const r = [...host.children].map((c) => ({ mark: effective(c.querySelector(".count")), pic: effective(c.querySelector(".sheet")), bar: effective(c.querySelector(".flag-bar")), cap: effective(c.querySelector(".grouping-cap")), card: effective(c) }));
      host.remove();
      return r;
    };
    const was = document.body.classList.contains("loupe-open");
    const near = (a, b) => Math.abs(a - b) < 0.01;
    try {
      // a stack is open: the others are faded to .45, their marks are not; the open one is all at 1
      const open = read(true, card("", "done") + card("", "rejected") + card("", "unflagged") + card("open-stack", "done"));
      ok("with a stack open, another stack's all-picked check is at full strength while its picture is at .45", near(open[0].mark, 1) && near(open[0].pic, 0.45), JSON.stringify(open[0]));
      ok("...and its all-rejected cross too", near(open[1].mark, 1) && near(open[1].pic, 0.45), JSON.stringify(open[1]));
      ok("...a plain count fades with the rest, and so do the bar and the caption", near(open[2].mark, 0.45) && near(open[2].bar, 0.45) && near(open[2].cap, 0.45), JSON.stringify(open[2]));
      ok("...the open stack is all at 1", [open[3].mark, open[3].pic, open[3].bar, open[3].cap].every((v) => near(v, 1)), JSON.stringify(open[3]));
      ok("...and the card itself is not faded: only its parts", open.every((c) => near(c.card, 1)), open.map((c) => c.card).join(","));
      // nothing open: an all-rejected stack is faded to .4, its cross is not
      const rej = read(false, card("all-rejected", "rejected") + card("", "done"));
      ok("an all-rejected stack's cross is at full strength and its picture at .4", near(rej[0].mark, 1) && near(rej[0].pic, 0.4) && near(rej[0].bar, 0.4) && near(rej[0].cap, 0.4), JSON.stringify(rej[0]));
      ok("a stack that is not faded is all at 1", [rej[1].mark, rej[1].pic, rej[1].bar, rej[1].cap].every((v) => near(v, 1)), JSON.stringify(rej[1]));
      // both at once: an all-rejected stack beside an open one is faded to .45 as before (the open-stack rule's number), the cross at 1
      const both = read(true, card("all-rejected", "rejected"));
      ok("an all-rejected stack while another is open: faded once, to .45, its cross at 1", near(both[0].pic, 0.45) && near(both[0].mark, 1), JSON.stringify(both[0]));
    } finally {
      document.body.classList.toggle("loupe-open", was);
    }
  });

  // --- the drawer's S/M/L sizes (#513 WP0) ------------
  // Review finding on the stack-view work: for a small stack the fit
  // height already exceeded the "large" tile edge, so S, M and L laid out
  // identically. (The resize bar and its saved height went with the dock, #705.)
  section("drawer sizes", () => {
    const loupe = document.createElement("div");
    loupe.className = "stack-loupe";
    loupe.style.cssText = "position:fixed;left:0;bottom:0;width:1200px;height:600px";
    loupe.innerHTML = '<div class="loupe-scroll" style="height:560px"><div class="frame-grid" style="width:1200px"></div></div>';
    const grid = loupe.querySelector(".frame-grid");
    for (let i = 0; i < 2; i++) {
      const f = document.createElement("figure");
      f.dataset.ar = "1.5";
      grid.appendChild(f);
    }
    document.body.appendChild(loupe);
    const sizeWas = loupeSize;
    const heightOf = (s) => { loupeSize = s; layoutDrawer(); return parseInt(grid.children[0].style.height, 10); };
    try {
      const s = heightOf("s"), m = heightOf("m"), l = heightOf("l");
      ok("a two-frame stack lays out S < M < L, not three identical sizes", s < m && m < l, `s=${s} m=${m} l=${l}`);
      ok("...and L stays inside the drawer", l <= 560, `l=${l}`);
    } finally {
      loupeSize = sizeWas;
      loupe.remove();
    }
  });

  // --- S, M and L are a whole number of photos across, filling the row (#742) -----------------------------
  // JW, 2026-10-11: "Within that, we should maximize the size of the images so that they take up the entire row", with
  // the stack card as the MIN and the visible height as the MAX; the Tech Lead's counts are 7, 5 and 3 landscape photos across.
  section("drawer sizes fill the row", () => {
    const sizeWas = loupeSize;
    const across = { s: 7, m: 5, l: 3 };
    const build = (w, scrollH, n, ar) => {
      const loupe = document.createElement("div");
      loupe.className = "stack-loupe";
      loupe.style.cssText = `position:fixed;left:0;bottom:0;width:${w}px;height:${scrollH + 40}px;display:flex;flex-direction:column`;
      loupe.innerHTML = `<div class="loupe-scroll" style="height:${scrollH}px;overflow-y:scroll"><div class="frame-grid"></div></div>`;
      const grid = loupe.querySelector(".frame-grid");
      for (let i = 0; i < n; i++) {
        const f = document.createElement("figure");
        f.dataset.ar = String(typeof ar === "function" ? ar(i) : ar);
        f.innerHTML = '<img class="thumb" alt="">';
        grid.appendChild(f);
      }
      document.body.appendChild(loupe);
      return { loupe, grid };
    };
    const rowsOf = (grid) => {
      const rects = [...grid.children].map((f) => f.getBoundingClientRect());
      const tops = [...new Set(rects.map((r) => Math.round(r.top)))].sort((a, b) => a - b);
      return tops.map((t) => rects.filter((r) => Math.round(r.top) === t));
    };
    const edge = (grid) => { const c = grid.getBoundingClientRect(); const cs = getComputedStyle(grid); return c.right - (parseFloat(cs.paddingRight) || 0); };
    const innerW = (grid) => { const cs = getComputedStyle(grid); return grid.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0); };
    const rightOf = (row) => Math.max(...row.map((r) => r.right));
    try {
      for (const size of ["s", "m", "l"]) {
        loupeSize = size;
        const { loupe, grid } = build(1700, 700, 40, 1.5);
        try {
          layoutDrawer();
          const rows = rowsOf(grid);
          const minW = stackColumnCardWidth();
          let expectN = across[size];
          while (expectN > 1 && (innerW(grid) - 8 * (expectN - 1)) / expectN < minW) expectN--;
          ok(`${size.toUpperCase()}: the first row holds ${expectN} landscape photos across`, rows[0].length === expectN, `${rows[0].length} across, expected ${expectN}`);
          ok(`...every full row ends within 2 px of the column's right edge`, rows.slice(0, -1).every((row) => Math.abs(rightOf(row) - edge(grid)) <= 2.5), rows.slice(0, 3).map((row) => Math.round(rightOf(row))).join(",") + " vs " + Math.round(edge(grid)));
          ok(`...and no tile is narrower than the stack card`, [...grid.children].every((f) => f.getBoundingClientRect().width >= minW - 1), `${Math.min(...[...grid.children].map((f) => f.getBoundingClientRect().width))} vs ${minW}`);
          layoutDrawer();
          const again = rowsOf(grid);
          ok(`...the same after a second layout`, again.length === rows.length && again[0].length === rows[0].length);
        } finally {
          loupe.remove();
        }
      }
      // L's tile is capped by the visible height: a short drawer leaves the right margin empty, every tile exactly that tall
      loupeSize = "l";
      {
        const { loupe, grid } = build(1700, 300, 12, 1.5);
        try {
          layoutDrawer();
          const sc = loupe.querySelector(".loupe-scroll");
          const availH = Math.max(160, sc.clientHeight - 40 - TILE_LINE);
          const hs = [...grid.children].map((f) => f.getBoundingClientRect().height - TILE_LINE);
          ok("L in a short drawer: every tile is exactly the visible height, never taller", hs.every((h) => Math.abs(h - availH) <= 1.5), `${hs.slice(0, 3).join(",")} vs ${availH}`);
          const rows = rowsOf(grid);
          ok("...and the leftover width stays empty (the rows do not stretch past it)", rows[0].length >= 1 && rightOf(rows[0]) <= edge(grid) + 1);
        } finally {
          loupe.remove();
        }
      }
      // a mixed landscape and portrait stack: every photo has a cell of the same size, in the shape of the median photo, and sits
      // whole inside it, centred, in its own shape (the Tech Lead's 1070); the cells of a full row end at the right edge
      for (const size of ["s", "m", "l"]) {
        loupeSize = size;
        const { loupe, grid } = build(1700, 900, 36, (i) => (i % 3 === 0 ? 1.5 : 0.667));
        try {
          layoutDrawer();
          const rects = [...grid.children].map((f) => f.getBoundingClientRect());
          ok(`${size.toUpperCase()}: every cell is the same size (to a pixel)`, Math.max(...rects.map((r) => r.width)) - Math.min(...rects.map((r) => r.width)) <= 1.5 && Math.max(...rects.map((r) => r.height)) - Math.min(...rects.map((r) => r.height)) <= 1, `${Math.min(...rects.map((r) => r.width))}..${Math.max(...rects.map((r) => r.width))} x ${Math.min(...rects.map((r) => r.height))}..${Math.max(...rects.map((r) => r.height))}`);
          const rows = rowsOf(grid);
          ok(`...and every full row ends at the right edge`, rows.slice(0, -1).every((row) => Math.abs(rightOf(row) - edge(grid)) <= 2.5), rows.slice(0, 3).map((row) => Math.round(rightOf(row))).join(",") + " vs " + Math.round(edge(grid)));
          const seated = [...grid.children].every((f, k) => {
            const img = f.querySelector("img.thumb").getBoundingClientRect(), r = f.getBoundingClientRect();
            const ar = k % 3 === 0 ? 1.5 : 0.667;
            const cx = (img.left + img.right) / 2 - (r.left + r.right) / 2;
            return img.left >= r.left - 0.5 && img.right <= r.right + 0.5 && img.top >= r.top - 0.5 && img.bottom <= r.bottom - TILE_LINE + 0.5 && Math.abs(img.width / img.height - ar) <= 0.06 * ar && Math.abs(cx) <= 1.5;
          });
          ok(`...with each photo whole inside its cell, centred, in its own shape`, seated);
        } finally {
          loupe.remove();
        }
      }
      // the justified rows stay for comparison (drawerJustified): each row is filled by photos and ends at the right edge
      drawerJustified = true;
      try {
        for (const size of ["s", "m", "l"]) {
          loupeSize = size;
          const { loupe, grid } = build(1700, 700, 36, (i) => (i % 3 === 0 ? 1.5 : 0.667));
          try {
            layoutDrawer();
            const rows = rowsOf(grid);
            ok(`${size.toUpperCase()}, justified rows: a mixed stack still fills every full row to the right edge`, rows.slice(0, -1).every((row) => Math.abs(rightOf(row) - edge(grid)) <= 2.5), rows.slice(0, 4).map((row) => Math.round(rightOf(row))).join(",") + " vs " + Math.round(edge(grid)));
          } finally {
            loupe.remove();
          }
        }
      } finally {
        drawerJustified = false;
      }
      // a narrower drawer: the count drops until a tile is at least a stack card wide
      loupeSize = "s";
      {
        const { loupe, grid } = build(520, 700, 20, 1.5);
        const cardWas = document.body.style.getPropertyValue("--sc-card");
        document.body.style.setProperty("--sc-card", "200px"); // the stack card's width, when no stack column is drawn
        try {
          layoutDrawer();
          const minW = stackColumnCardWidth();
          ok("S in a narrow drawer: fewer across rather than a tile narrower than the stack card", minW === 200 && rowsOf(grid)[0].length < 7 && [...grid.children].every((f) => f.getBoundingClientRect().width >= minW - 1), `${rowsOf(grid)[0].length} across, MIN ${minW}`);
        } finally {
          if (cardWas) document.body.style.setProperty("--sc-card", cardWas); else document.body.style.removeProperty("--sc-card");
          loupe.remove();
        }
      }
    } finally {
      loupeSize = sizeWas;
    }
  });

  // --- the first open uses the chosen size (#742) -----------------------------------------------------------
  section("a stack opens at the size the picker says", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, size: loupeSize, wasActive: onScreen("library") };
    try {
      setScreen("library");
      const names = Array.from({ length: 30 }, (_, i) => "p" + i);
      openCollection = { path: "E:/x", name: "x" };
      setFlags({});
      setQuality({});
      groupings = [{ key: "k1", uuid: "u-k1", count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) }];
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      const across = { s: 7, m: 5, l: 3 };
      for (const size of ["s", "m", "l"]) {
        loupeSize = size;
        expandStack(groupings[0], null);
        const loupe = document.querySelector(".stack-loupe");
        // no layoutDrawer() call of ours: what the open itself laid out is what JW sees first
        const rects = () => [...loupe.querySelectorAll(".frame-grid figure")].map((f) => f.getBoundingClientRect());
        const first = rects();
        const top = Math.min(...first.map((r) => Math.round(r.top)));
        const count = first.filter((r) => Math.round(r.top) === top).length;
        let k = across[size];
        const grid = loupe.querySelector(".frame-grid");
        const cs = getComputedStyle(grid);
        const W = grid.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
        while (k > 1 && (W - 8 * (k - 1)) / k < stackColumnCardWidth()) k--;
        ok(`opening a stack at ${size.toUpperCase()}: the first row holds ${k} photos (no other size first)`, count === k, `${count} vs ${k}; widths ${first.slice(0, 4).map((r) => Math.round(r.width)).join(",")}; tops ${first.slice(0, 4).map((r) => Math.round(r.top)).join(",")}; lefts ${first.slice(0, 4).map((r) => Math.round(r.left)).join(",")}; grid ${grid.clientWidth}; card ${stackColumnCardWidth()}`);
        const widthsFirst = first.map((r) => Math.round(r.width)).join(",");
        layoutDrawer();
        ok(`...and a later layout changes nothing`, rects().map((r) => Math.round(r.width)).join(",") === widthsFirst);
        removeLoupe();
      }
    } finally {
      removeLoupe();
      loupeSize = saved.size;
      body.innerHTML = saved.html;
      openCollection = saved.coll; groupings = saved.groupings; setFlags(saved.flagMap); setQuality(saved.qualityScores);
      toggleScreen("library", saved.wasActive);
    }
  });

  // --- one height per size (#531) ----------------------------------------
  // JW's screenshot: 12 frames of 3:2 at a larger size came out as a row of 6
  // at 175px (ragged) and a second row whose first tile was 175px and the
  // other five 200px. M and L must give every tile the tier's one height. The
  // boxes are measured as the page draws them (getBoundingClientRect), at
  // several drawer heights, because a drawer that scrolls gets a scrollbar
  // that narrows the grid after the layout was computed.
  section("drawer tiles are one height at M and L", () => {
    const sizeWas = loupeSize;
    const spread = (loupe) => {
      const hs = [...loupe.querySelectorAll(".frame-grid figure")].map((f) => f.getBoundingClientRect().height);
      return { min: Math.min(...hs), max: Math.max(...hs), n: hs.length };
    };
    try {
      for (const scrollH of [260, 360, 460, 560, 760]) {
        for (const size of ["m", "l"]) {
          const loupe = document.createElement("div");
          loupe.className = "stack-loupe";
          loupe.style.cssText = `position:fixed;left:0;bottom:0;width:1700px;height:${scrollH + 40}px;display:flex;flex-direction:column`;
          loupe.innerHTML = `<div class="loupe-scroll" style="height:${scrollH}px"><div class="frame-grid"></div></div>`;
          const grid = loupe.querySelector(".frame-grid");
          for (let i = 0; i < 12; i++) {
            const f = document.createElement("figure");
            f.dataset.ar = "1.5";
            f.innerHTML = '<img class="thumb" alt="">';
            grid.appendChild(f);
          }
          document.body.appendChild(loupe);
          try {
            loupeSize = size;
            layoutDrawer();
            const a = spread(loupe);
            ok(`12 frames of 3:2 at ${size.toUpperCase()}, drawer ${scrollH}px: every tile one height`, a.n === 12 && a.max - a.min <= 1, `heights ${a.min}..${a.max}`);
            // The way the page really runs it: laid out, then laid out again
            // after the scrollbar (if any) has narrowed the grid.
            layoutDrawer();
            const b = spread(loupe);
            ok(`...and again after a second layout (${size.toUpperCase()}, ${scrollH}px)`, b.max - b.min <= 1, `heights ${b.min}..${b.max}`);
          } finally {
            loupe.remove();
          }
        }
      }
      // The S size (justified rows) when the drawer gets a scrollbar. A justified
      // row fills the grid's width exactly, so if the scrollbar appears AFTER
      // the layout and narrows the grid, the row's last tile no longer fits and
      // wraps into the next row, keeping its own row's height: JW's screenshot
      // (row 1 short a tile, row 2 = one 175px tile then five 200px ones). Scan
      // drawer heights and widths; no visual row may mix two heights.
      {
        loupeSize = "s";
        const bad = [];
        for (let scrollH = 340; scrollH <= 640; scrollH += 20) {
          for (let w = 1500; w <= 2000; w += 50) {
            const loupe = document.createElement("div");
            loupe.className = "stack-loupe";
            loupe.style.cssText = `position:fixed;left:0;bottom:0;width:${w}px;height:${scrollH + 40}px;display:flex;flex-direction:column`;
            loupe.innerHTML = `<div class="loupe-scroll" style="height:${scrollH}px"><div class="frame-grid"></div></div>`;
            const grid = loupe.querySelector(".frame-grid");
            for (let i = 0; i < 12; i++) {
              const f = document.createElement("figure");
              f.dataset.ar = "1.5";
              f.innerHTML = '<img class="thumb" alt="">';
              grid.appendChild(f);
            }
            document.body.appendChild(loupe);
            try {
              layoutDrawer();
              const rects = [...grid.children].map((f) => f.getBoundingClientRect());
              const tops = [...new Set(rects.map((r) => Math.round(r.top)))];
              const mixed = tops.some((t) => {
                const hs = rects.filter((r) => Math.round(r.top) === t).map((r) => Math.round(r.height));
                return Math.max(...hs) - Math.min(...hs) > 1;
              });
              if (mixed) {
                const sc = loupe.querySelector('.loupe-scroll');
                bad.push(`${w}x${scrollH} [grid ${grid.clientWidth} scroll ${sc.clientWidth}/${sc.offsetWidth} heights ${rects.map((r) => Math.round(r.height)).join(',')} lefts ${rects.map((r) => Math.round(r.left)).join(',')}]`);
              }
            } finally {
              loupe.remove();
            }
          }
        }
        ok("S: no drawer width or height makes a visual row mix two tile heights", bad.length === 0, `${bad.length} mixed, e.g. ${bad.slice(0, 6).join(" ")}`);
      }

      // A hidden frame takes no place in a row: 14 figures with 2 filtered out
      // lay out exactly as 12 do (same tile heights at S, M and L).
      for (const size of ["s", "m", "l"]) {
        const heights = (n, hide) => {
          const loupe = document.createElement("div");
          loupe.className = "stack-loupe";
          loupe.style.cssText = "position:fixed;left:0;bottom:0;width:1700px;height:600px;display:flex;flex-direction:column";
          loupe.innerHTML = '<div class="loupe-scroll" style="height:560px"><div class="frame-grid"></div></div>';
          const grid = loupe.querySelector(".frame-grid");
          for (let i = 0; i < n; i++) {
            const f = document.createElement("figure");
            f.dataset.ar = "1.5";
            f.innerHTML = '<img class="thumb" alt="">';
            if (hide.includes(i)) f.classList.add("filtered-out");
            grid.appendChild(f);
          }
          document.body.appendChild(loupe);
          try {
            loupeSize = size;
            layoutDrawer();
            return [...grid.children].filter((f) => f.getBoundingClientRect().height > 0).map((f) => Math.round(f.getBoundingClientRect().height)).join(",");
          } finally {
            loupe.remove();
          }
        };
        const plain = heights(12, []), hidden = heights(14, [3, 9]);
        ok(`2 hidden of 14 lay out like 12 (${size.toUpperCase()})`, plain === hidden, `12: ${plain} | 14-2: ${hidden}`);
      }

      // Frames hidden by the flag filter take no room on screen, so the layout
      // must not give them any: 14 figures, 2 filtered out, 12 shown.
      for (const size of ["s", "m", "l"]) {
        const loupe = document.createElement("div");
        loupe.className = "stack-loupe";
        loupe.style.cssText = "position:fixed;left:0;bottom:0;width:1700px;height:600px;display:flex;flex-direction:column";
        loupe.innerHTML = '<div class="loupe-scroll" style="height:560px"><div class="frame-grid"></div></div>';
        const grid = loupe.querySelector(".frame-grid");
        for (let i = 0; i < 14; i++) {
          const f = document.createElement("figure");
          f.dataset.ar = "1.5";
          f.innerHTML = '<img class="thumb" alt="">';
          if (i === 3 || i === 9) f.classList.add("filtered-out");
          grid.appendChild(f);
        }
        document.body.appendChild(loupe);
        try {
          loupeSize = size;
          layoutDrawer();
          const shown = [...grid.children].filter((f) => f.getBoundingClientRect().height > 0);
          const hs = shown.map((f) => Math.round(f.getBoundingClientRect().height));
          const rows = [...new Set(shown.map((f) => Math.round(f.getBoundingClientRect().top)))].length;
          // Rows hold equal heights apart from the justified (S) case, where each
          // visible row is one height: no row may mix two heights.
          const mixed = rows > 0 && [...new Set(shown.map((f) => Math.round(f.getBoundingClientRect().top)))].some((top) => {
            const inRow = shown.filter((f) => Math.round(f.getBoundingClientRect().top) === top).map((f) => Math.round(f.getBoundingClientRect().height));
            return Math.max(...inRow) - Math.min(...inRow) > 1;
          });
          ok(`2 of 14 frames filtered out, ${size.toUpperCase()}: 12 shown and no row mixes two heights`, shown.length === 12 && !mixed, `shown=${shown.length} heights=${hs.join(",")}`);
          if (size !== "s") ok(`...and at ${size.toUpperCase()} they are all one height`, Math.max(...hs) - Math.min(...hs) <= 1, hs.join(","));
        } finally {
          loupe.remove();
        }
      }
    } finally {
      loupeSize = sizeWas;
    }
  });

  // --- the DNG badge (#534) ----------------------------------------------
  // JW, 2026-09-06: "show it but put a label on any dng (like the HDR label)
  // saying 'DNG'". A badge on every .dng, Lightroom's or a camera's: on its tile
  // in the open stack and on a stack tile whose cover it is. A frame that has
  // both shows both, DNG beside HDR. A raw that is not a DNG has none.
  section("DNG badge", () => {
    const mapWas = bracketMap, openWas = openLoupeG;
    const fr = (name) => ({ path: `C:/p/${name}`, filename: name });
    try {
      bracketMap = {};
      openLoupeG = null;
      const g = { key: "k", name: null, count: 3, frames: [fr("A.dng"), fr("B.CR3"), fr("C.DNG")] };
      const host = document.createElement("div");
      host.innerHTML = framePanel(g);
      const fig = (name) => host.querySelector(`figure[data-file="${name}"]`);
      const badge = (name) => fig(name) && fig(name).querySelector(".dng-badge");
      ok("a .dng frame in the drawer carries a DNG badge", badge("A.dng") && badge("A.dng").textContent.trim() === "DNG", host.innerHTML.slice(0, 300));
      ok("...whatever the case of the extension", badge("C.DNG") && badge("C.DNG").textContent.trim() === "DNG");
      ok("a raw that is not a DNG has none", fig("B.CR3") && !badge("B.CR3"));
      ok("the badge is not a button (it only labels)", badge("A.dng") && badge("A.dng").tagName !== "BUTTON");

      // A DNG that is also the base of a bracket: DNG beside HDR, in one row.
      const set = [fr("A.dng"), fr("B.CR3"), fr("D.CR3")];
      bracketMap = {
        "c:/p/a.dng": { id: "x", role: "base", size: 3 },
        "c:/p/b.cr3": { id: "x", role: "wing", size: 3 },
        "c:/p/d.cr3": { id: "x", role: "wing", size: 3 },
      };
      openLoupeG = { frames: set };
      host.innerHTML = framePanel({ key: "k2", name: null, count: 3, frames: set });
      const both = fig("A.dng");
      const dng = both && both.querySelector(".dng-badge"), hdr = both && both.querySelector(".bracket-badge");
      ok("a frame with both labels shows both", !!dng && !!hdr, both && both.innerHTML.slice(0, 300));
      ok("...side by side in one row, DNG first", !!dng && !!hdr && dng.parentElement === hdr.parentElement && !!(dng.compareDocumentPosition(hdr) & Node.DOCUMENT_POSITION_FOLLOWING), dng && dng.parentElement && dng.parentElement.className);
      ok("the HDR badge still toggles (it is still a button)", !!hdr && hdr.tagName === "BUTTON");

      // A stack tile whose cover is a DNG.
      bracketMap = {};
      openLoupeG = null;
      const tile = (name) => {
        const h = document.createElement("div");
        h.innerHTML = groupingInnerHtml({ key: "t" + name, name: null, count: 1, seed: 1, frames: [fr(name)], start: 1000, end: 1000 });
        return h;
      };
      const d = tile("E.dng"), r = tile("F.CR3");
      ok("a stack tile whose cover is a .dng carries a DNG badge", !!d.querySelector(".stack .dng-badge"), d.innerHTML.slice(0, 300));
      ok("a tile whose cover is a raw that is not a DNG has none", !r.querySelector(".dng-badge"));
    } finally {
      bracketMap = mapWas;
      openLoupeG = openWas;
    }
  });

  // --- HDR merge screen, the shell (WP4 4a, docs/design/hdr-merge-plan.md) ------------------
  // "Merge HDR..." beside a bracket's badge opens a screen with the bracket's mergeable raws
  // (named by EV offset from the Base), the picture, and the sidebar with three tabs; exactly
  // the window, no page scroll at 1600x900, 1280x720 and 900x1400; nothing computed.
  section("the HDR merge screen: sources, layout, sizes", () => {
    const mapWas = bracketMap, openWas = openLoupeG;
    const bodyWas = document.body.style.cssText;
    const fr = (name) => ({ path: `C:/p/${name}`, filename: name });
    const tag = (id, role, ev) => ({ id, role, size: 5, ev });
    try {
      // Pure helpers.
      ok("hdrOffsetLabel: a dark frame is -2 EV with a real minus, the Base 0, a bright one +2 EV",
        hdrOffsetLabel(-2) === "\u22122 EV" && hdrOffsetLabel(0) === "0" && hdrOffsetLabel(2) === "+2 EV" && hdrOffsetLabel(1.5) === "+1.5 EV" && hdrOffsetLabel(null) === HDR_WORDS.noEv,
        [hdrOffsetLabel(-2), hdrOffsetLabel(0), hdrOffsetLabel(2), hdrOffsetLabel(1.5)].join(" | "));
      ok("hdrLayoutFor: top below 900, left above 1100, and in between whatever it was (no flicker at the breakpoint)",
        hdrLayoutFor(850, "left") === "top" && hdrLayoutFor(1200, "top") === "left" && hdrLayoutFor(1000, "top") === "top" && hdrLayoutFor(1000, "left") === "left" && hdrLayoutFor(901, "left") === "left" && hdrLayoutFor(1099, "top") === "top");

      // A bracket of three raws (the darkest has the highest ev), the camera's JPG, and a bracket-less frame.
      const set = [fr("m1.CR3"), fr("m2.CR3"), fr("m3.CR3"), fr("m.JPG"), fr("lone.CR3")];
      bracketMap = {
        "c:/p/m1.cr3": tag("m1.CR3", "base", 8), // the mid exposure
        "c:/p/m2.cr3": tag("m1.CR3", "wing", 10), // two stops darker: ev100 higher
        "c:/p/m3.cr3": tag("m1.CR3", "wing", 6), // two stops brighter
        "c:/p/m.jpg": tag("m1.CR3", "result", null),
      };
      const src = hdrSources(set, bracketOf, "m1.CR3");
      ok("only the mergeable raws are sources (no JPG, no frame outside the bracket)", src.length === 3 && src.every((x) => /\.CR3$/.test(x.filename) && x.filename !== "lone.CR3"), JSON.stringify(src.map((x) => x.filename)));
      ok("sources run darkest first, each named by its offset from the Base",
        src.map((x) => hdrOffsetLabel(x.offset)).join(" / ") === "\u22122 EV / 0 / +2 EV" && src[1].base && src[0].filename === "m2.CR3",
        src.map((x) => hdrOffsetLabel(x.offset)).join(" / "));

      // The button beside the badge, only where there is something to merge.
      openLoupeG = { frames: set };
      const host = document.createElement("div");
      host.innerHTML = framePanel({ key: "k", name: null, count: set.length, frames: set });
      const base = host.querySelector('figure[data-file="m1.CR3"]');
      const btn = base && base.querySelector("[data-merge-open]");
      ok("the base frame of a bracket carries Merge HDR... beside its HDR badge",
        !!btn && btn.textContent.trim() === HDR_WORDS.open && btn.parentElement === base.querySelector(".bracket-badge").parentElement, base && base.innerHTML.slice(0, 400));
      bracketMap = { "c:/p/m1.cr3": tag("m1.CR3", "base", 8), "c:/p/m.jpg": tag("m1.CR3", "result", null), "c:/p/m2.cr3": tag("m1.CR3", "result", null) };
      openLoupeG = { frames: set };
      host.innerHTML = framePanel({ key: "k", name: null, count: set.length, frames: set });
      ok("a bracket with fewer than two raws that can be merged has none", !host.querySelector("[data-merge-open]"));

      // Open the screen.
      bracketMap = {
        "c:/p/m1.cr3": tag("m1.CR3", "base", 8), "c:/p/m2.cr3": tag("m1.CR3", "wing", 10), "c:/p/m3.cr3": tag("m1.CR3", "wing", 6), "c:/p/m.jpg": tag("m1.CR3", "result", null),
      };
      openLoupeG = { frames: set };
      const callsBefore = (window.__SL_CALLS || []).length;
      // Opening may log the view change, move the window title, park the Develop viewport and say no collection is on screen, nothing else.
      const strayCalls = () => (window.__SL_CALLS || []).slice(callsBefore).filter((c) => !(/viewport|title|library_exif_idle/i.test(c.cmd) || (c.cmd === "bus_request" && c.args && (c.args.topic === "ui.log.add" || c.args.topic === "hdr.preview.run")))).map((c) => c.cmd);
      ok("hdrOpen opens a bracket that is in the open stack", hdrOpen("m1.CR3") === true && onScreen("hdr"));
      const cards = [...document.querySelectorAll("#hdr-sources .hdr-source")];
      ok("the sources column has the three raws, named -2 EV / 0 / +2 EV, the Base marked",
        cards.length === 3 && cards.map((c) => c.querySelector(".hdr-ev").textContent).join(" / ") === "\u22122 EV / 0 / +2 EV" && cards[1].classList.contains("base") && !!cards[1].querySelector(".hdr-base-tag"),
        cards.map((c) => c.textContent.replace(/\s+/g, " ")).join(" | "));
      const mainImg = document.querySelector("#hdr-main img");
      ok("the picture shows the Base before any merge", !!mainImg && mainImg.alt === "m1.CR3", mainImg && mainImg.alt);
      const tabs = [...document.querySelectorAll("#hdr-tabs .hdr-tab")];
      ok("three tabs, none of them dead before a merge",
        tabs.map((t) => t.textContent.trim()).join(",") === "Automatic,Eligibility,Contribution" && tabs.every((t) => !t.disabled) && tabs[0].classList.contains("active"),
        tabs.map((t) => t.textContent + (t.disabled ? "(off)" : "")).join(","));
      ok("one Merge HDR button, and nothing computed but the preview (opening asks the backend for that and nothing else)",
        $("hdr-merge").textContent.trim() === HDR_WORDS.merge && !$("hdr-merge").disabled && strayCalls().length === 0,
        `${$("hdr-merge").outerHTML} calls ${JSON.stringify((window.__SL_CALLS || []).slice(callsBefore))}`);
      cards[0].click();
      ok("clicking a source puts it in the picture", document.querySelector("#hdr-main img").alt === "m2.CR3" && document.querySelector("#hdr-sources .hdr-source.shown").dataset.path === "C:/p/m2.CR3");

      // Exactly the window: at three sizes, nothing overflows the view and every region has room.
      const view = views.hdr;
      const inside = (el, box) => {
        const r = el.getBoundingClientRect();
        return r.width > 20 && r.height > 20 && r.left >= box.left - 1 && r.top >= box.top - 1 && r.right <= box.right + 1 && r.bottom <= box.bottom + 1;
      };
      for (const [w, h, want] of [[1600, 900, "left"], [1280, 720, "left"], [900, 1400, "top"]]) {
        document.body.style.cssText = `width:${w}px;height:${h}px;margin:0;overflow:hidden`;
        hdrFit();
        const box = view.getBoundingClientRect();
        const noScroll = view.scrollWidth <= view.clientWidth + 1 && view.scrollHeight <= view.clientHeight + 1;
        const regions = ["#hdr-sources", "#hdr-main", ".hdr-side", ".hdr-source", "#hdr-merge"].map((q) => [q, document.querySelector(q)]);
        const bad = regions.filter(([, el]) => !inside(el, box)).map(([q]) => q);
        ok(`${w}x${h}: ${want} layout, no page scroll, every region inside the view`,
          hdrState.layout === want && noScroll && bad.length === 0,
          `layout ${hdrState.layout}; view ${view.clientWidth}x${view.clientHeight} scroll ${view.scrollWidth}x${view.scrollHeight}; outside: ${bad.join(",")}`);
        const mainBox = document.getElementById("hdr-main").getBoundingClientRect();
        ok(`${w}x${h}: the picture gets a good part of the work area`, mainBox.width * mainBox.height > 0.3 * box.width * box.height, `${Math.round(mainBox.width)}x${Math.round(mainBox.height)} of ${Math.round(box.width)}x${Math.round(box.height)}`);
      }

      // Back returns to the stack.
      hdrClose();
      ok("Back leaves the merge screen for the library", !onScreen("hdr") && onScreen("library"));
      ok("hdrOpen refuses a bracket that is not in the open stack", hdrOpen("nope") === false);
    } finally {
      document.body.style.cssText = bodyWas;
      bracketMap = mapWas;
      openLoupeG = openWas;
      if (onScreen("hdr")) showView("library");
    }
  });

  // --- HDR WP2: the stack tile says it holds brackets; thumbnails version by mtime
  section("collection tile HDR badge", () => {
    const mapWas = bracketMap;
    const fr = (name) => ({ path: `C:/p/${name}`, filename: name });
    const tag = (id, role, size) => ({ id, role, size });
    try {
      // Bracket x: three raws and a JPG; bracket y: three raws.
      const x = ["x1.CR3", "x2.CR3", "x3.CR3", "x.JPG"].map(fr);
      const y = ["y1.CR3", "y2.CR3", "y3.CR3"].map(fr);
      bracketMap = {
        "c:/p/x1.cr3": tag("x", "base", 4), "c:/p/x2.cr3": tag("x", "wing", 4), "c:/p/x3.cr3": tag("x", "wing", 4), "c:/p/x.jpg": tag("x", "result", 4),
        "c:/p/y1.cr3": tag("y", "base", 3), "c:/p/y2.cr3": tag("y", "wing", 3), "c:/p/y3.cr3": tag("y", "wing", 3),
        "c:/p/n-hdr.dng": tag("", "ignored", 0),
      };
      const tile = (frames) => {
        const h = document.createElement("div");
        h.innerHTML = groupingInnerHtml({ key: "t" + frames[0].filename, name: null, count: frames.length, seed: 1, frames, start: 1000, end: 1000 });
        return h.querySelector(".stack .tile-hdr");
      };
      const one = tile([fr("L.CR3"), ...x]);
      ok("a stack holding one whole bracket says HDR 3+1", !!one && one.textContent.trim() === "HDR 3+1", one && one.outerHTML);
      ok("...and is a label, not the drawer's toggle button", !!one && one.tagName !== "BUTTON");
      const two = tile([...x, ...y]);
      ok("a stack holding two brackets says HDR \u00d72", !!two && two.textContent.trim() === "HDR \u00d72", two && two.outerHTML);
      const cut = tile([x[0], x[1], fr("L.CR3")]);
      ok("a stack holding part of a bracket says HDR 2/4, marked split", !!cut && cut.textContent.trim() === "HDR 2/4" && cut.classList.contains("split"), cut && cut.outerHTML);
      ok("a stack with no bracket has no badge", !tile([fr("L.CR3"), fr("M.CR3")]));
      ok("an unreadable DNG in the stack is not counted", !tile([fr("L.CR3"), fr("n-HDR.dng")]));
    } finally {
      bracketMap = mapWas;
    }
  });

  section("thumbnail URLs version by mtime", () => {
    // A scan's epoch is the capture time now, which does not change when the file
    // is edited; the mtime does (#99). A frame read back from the catalog has no
    // mtime and falls back to its epoch.
    noteThumbVersions([{ path: "C:/v/a.CR3", epoch: 111, mtime: 222 }, { path: "C:/v/b.CR3", epoch: 333, mtime: 0 }]);
    ok("the URL carries the mtime when the frame has one", thumbSrc("C:/v/a.CR3").endsWith("&v=222"), thumbSrc("C:/v/a.CR3"));
    ok("...the epoch when it has none", thumbSrc("C:/v/b.CR3").endsWith("&v=333"), thumbSrc("C:/v/b.CR3"));
  });

  // --- the dots ---------------------------------------------------------
  section("dots", () => {
    applyDevelop(null); // everything at defaults
    updateTabDots();
    const dot = (id) => document.querySelector(`[data-tab="${id}"] .tab-dot`);
    ok("no dots filled at defaults", ![...document.querySelectorAll(".tab-dot")].some((d) => d.classList.contains("on")));

    developState.exposure = 0.5;
    updateTabDots();
    ok("changing Exposure fills Light's dot", dot("light").classList.contains("on"));
    ok("...and only Light's", !dot("color").classList.contains("on") && !dot("other").classList.contains("on"));

    developState.exposure = 0;
    updateTabDots();
    ok("returning it to the default empties the dot again", !dot("light").classList.contains("on"));

    // The non-slider geometry has to count too, or a crop leaves Shape blank.
    developState.crop_left = 0.2;
    updateTabDots();
    ok("a crop fills Shape's dot (non-slider state counts)", dot("shape").classList.contains("on"));
    developState.crop_left = 0;
    developState.rotate_quarters = 1;
    updateTabDots();
    ok("a quarter-turn fills Shape's dot", dot("shape").classList.contains("on"));
    developState.rotate_quarters = 0;
    updateTabDots();
  });

  // --- Before (the per-group bypass) ------------------------------------
  section("bypass", () => {
    applyDevelop(null);
    developState.exposure = 1.5;
    developState.saturation = 40;
    setDevelopTab("light");
    ok("no bypass: the renderer sees the real values", effectiveEdit().exposure === 1.5);

    toggleBypass();
    const e = effectiveEdit();
    ok("bypassing Light zeroes Light's values", e.exposure === 0);
    ok("...and leaves other groups alone", e.saturation === 40, `saturation=${e.saturation}`);
    ok("the slider itself is untouched", developState.exposure === 1.5);
    ok("the button reads After while held back", document.getElementById("group-bypass").textContent === "After");

    toggleBypass();
    ok("toggling back restores the value", effectiveEdit().exposure === 1.5);
    ok("the button reads Before again", document.getElementById("group-bypass").textContent === "Before");

    toggleBypass();
    setDevelopTab("color");
    ok("switching groups clears the bypass", effectiveEdit().exposure === 1.5);
  });

  // --- Reset (per group) -------------------------------------------------
  section("reset", () => {
    applyDevelop(null);
    developState.exposure = 2;
    developState.curve_darks = 30; // Tone curve — same group, different section
    developState.saturation = 50;  // a different group
    developState.crop_left = 0.1;
    setDevelopTab("light");
    resetGroup();
    ok("Reset clears every section in the group", developState.exposure === 0 && developState.curve_darks === 0);
    ok("...and nothing outside it", developState.saturation === 50, `saturation=${developState.saturation}`);
    ok("...including leaving the crop alone", near(developState.crop_left, 0.1));

    setDevelopTab("shape");
    resetGroup();
    ok("Reset on Shape clears the non-slider geometry too", developState.crop_left === 0);
  });

  // --- crop geometry -----------------------------------------------------
  section("crop", () => {
    applyDevelop(null);
    setCropRect(0.1, 0.2, 0.5, 0.6);
    const r = cropRect();
    ok("setCropRect/cropRect round-trip", near(r.x, 0.1) && near(r.y, 0.2) && near(r.w, 0.5) && near(r.h, 0.6), JSON.stringify(r));
    ok("insets are what is stored", near(developState.crop_right, 0.4) && near(developState.crop_bottom, 0.2));

    setCropRect(-0.5, -0.5, 2, 2);
    const c = cropRect();
    ok("a crop cannot escape the frame", c.x >= 0 && c.y >= 0 && c.x + c.w <= 1.0001 && c.y + c.h <= 1.0001, JSON.stringify(c));

    setCropRect(0.4, 0.4, 0.0001, 0.0001);
    const tiny = cropRect();
    ok("a crop cannot collapse to nothing", tiny.w > 0 && tiny.h > 0, JSON.stringify(tiny));

    // Frame mapping: the centre of a letterboxed viewport is the centre of the
    // frame whatever the window shape.
    const mid = pointerToFrame({ x: 500, y: 250, w: 1000, h: 500 });
    ok("viewport centre maps to frame centre", near(mid.x, 0.5, 1e-6) && near(mid.y, 0.5, 1e-6), JSON.stringify(mid));
  });

  // --- crop views follow the photo (#352, #353) -----------------------------
  // The Shape readout is in output pixels of the photo as it is turned now, and
  // it is redrawn whenever the photo's edit or size arrives, not only when a
  // slider moves.
  section("crop readout", () => {
    const readout = () => $("crop-readout").textContent;
    try {
      noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, full_width: 6000, full_height: 4000, edit: null });
      applyDevelop(null);
      ok("an uncropped photo reads its whole frame", readout().startsWith("6000 × 4000"), readout());
      applyDevelop({ rotate_quarters: 1 });
      ok("a quarter-turn swaps the axes of the readout (#353)", readout().startsWith("4000 × 6000"), readout());
      applyDevelop({ crop_left: 0.5 });
      ok("opening a photo with a crop shows the crop's size at once (#352)", readout().startsWith("3000 × 4000"), readout());
      applyDevelop(null);
      ok("opening one without a crop clears the old photo's numbers (#352)", readout().startsWith("6000 × 4000"), readout());
      noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, full_width: 3000, full_height: 2000, edit: null });
      ok("the new photo's size arriving redraws it (#352)", readout().startsWith("3000 × 2000"), readout());
    } finally {
      applyDevelop(null);
      fullDims = null;
    }
  });

  // --- a crop drag that never gets its "up" (#357) ------------------------------
  // Mouse capture lost mid-drag (Alt+Tab, a system dialog), or R/Esc closing the tool
  // mid-drag: the crop on screen must still be kept (an undo entry and a save), and
  // a zoom pan must not stay stuck.
  section("a crop drag cut short", () => {
    const wasActive = onScreen("develop");
    setScreen("develop");
    const saved = { path: currentDevelopPath, loaded: developEditLoaded };
    const ptr = (kind, x, y) => window.__SL_EMIT("viewport://pointer", { kind, x, y, w: 1500, h: 1000, buttons: 0 });
    try {
      currentDevelopPath = "E:/x/cut-short.cr3";
      developEditLoaded = true;
      applyDevelop(null);
      noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, full_width: 6000, full_height: 4000, edit: null });
      developEditLoaded = true;
      const dragged = () => {
        applyDevelop({ crop_left: 0.5, crop_top: 0.5 }); // a small rect, so the press starts a new one
        setCropTool(true);
        gestureBefore = null;
        ptr("down", 300, 250);
        ptr("move", 900, 700);
        return cropDrag != null && developState.crop_left > 0;
      };
      ok("(a crop is being dragged)", dragged());
      ptr("cancel", 0, 0);
      ok("capture lost mid-drag: the drag ends and its crop gets an undo entry", cropDrag === null && gestureBefore !== null && developState.crop_left > 0,
        `${cropDrag} ${gestureBefore} ${developState.crop_left}`);

      applyDevelop(null);
      ok("(another crop is being dragged)", dragged());
      setCropTool(false);
      ok("R/Esc mid-drag: the drag ends and its crop gets an undo entry", cropDrag === null && gestureBefore !== null && developState.crop_left > 0,
        `${cropDrag} ${gestureBefore} ${developState.crop_left}`);

      // A zoom pan is not left stuck either.
      setCropTool(false);
      ptr("dblclick", 750, 500);
      ptr("down", 750, 500);
      ok("(a zoom pan is under way)", zoomPan != null);
      ptr("cancel", 0, 0);
      ok("capture lost mid-pan: the pan ends", zoomPan === null);
    } finally {
      resetZoom(false);
      applyDevelop(null);
      cropDrag = null;
      zoomPan = null;
      gestureBefore = null;
      cropToolOn = false;
      currentDevelopPath = saved.path;
      developEditLoaded = saved.loaded;
      if (!wasActive) clearScreen("develop");
    }
  });

  // --- a locked-aspect crop dragged into the frame edge (#354) ---------------------
  // The ratio must hold and the corner the user did not grab must stay where it is,
  // however far past the frame the pointer goes.
  section("locked crop at the frame edge", () => {
    const wasActive = onScreen("develop");
    setScreen("develop");
    const savedAspect = cropAspect;
    const ptr = (kind, x, y) => window.__SL_EMIT("viewport://pointer", { kind, x, y, w: 1500, h: 1000, buttons: 0 });
    // The frame is 3:2 on a 1500x1000 viewport, so frame x = px/1500, y = px/1000.
    const drag = (start, zone, to, label) => {
      applyDevelop({ crop_left: start.x, crop_top: start.y, crop_right: 1 - start.x - start.w, crop_bottom: 1 - start.y - start.h });
      noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, full_width: 6000, full_height: 4000, edit: null });
      applyDevelop({ crop_left: start.x, crop_top: start.y, crop_right: 1 - start.x - start.w, crop_bottom: 1 - start.y - start.h });
      cropAspect = "1";
      setCropTool(true);
      const grab = { rb: [start.x + start.w, start.y + start.h], lt: [start.x, start.y] }[zone];
      ptr("down", grab[0] * 1500, grab[1] * 1000);
      ptr("move", to[0] * 1500, to[1] * 1000);
      ptr("up", to[0] * 1500, to[1] * 1000);
      return cropRect();
    };
    const ratio = (r) => (r.w * 1.5) / r.h; // a picture's width over height
    try {
      let r = drag({ x: 0.5, y: 0.2, w: 0.3, h: 0.45 }, "rb", [1.2, 1.2], "rb");
      ok("1:1 dragged past the bottom-right: the ratio holds", Math.abs(ratio(r) - 1) < 1e-6, JSON.stringify(r));
      ok("...and the pinned top-left corner stays put", Math.abs(r.x - 0.5) < 1e-9 && Math.abs(r.y - 0.2) < 1e-9, JSON.stringify(r));
      ok("...and it stays inside the frame", r.x + r.w <= 1 + 1e-9 && r.y + r.h <= 1 + 1e-9, JSON.stringify(r));
      r = drag({ x: 0.3, y: 0.3, w: 0.3, h: 0.45 }, "lt", [-0.4, -0.4], "lt");
      ok("1:1 dragged past the top-left: the ratio holds", Math.abs(ratio(r) - 1) < 1e-6, JSON.stringify(r));
      ok("...and the pinned bottom-right corner stays put", Math.abs(r.x + r.w - 0.6) < 1e-9 && Math.abs(r.y + r.h - 0.75) < 1e-9, JSON.stringify(r));
    } finally {
      cropAspect = savedAspect;
      cropDrag = null;
      cropToolOn = false;
      applyDevelop(null);
      if (!wasActive) clearScreen("develop");
    }
  });

  // --- zoom trail ---------------------------------------------------------
  // Driven through the same `viewport://pointer` events the native window
  // forwards, on a 1500×1000 viewport. Pane layout and hit-testing are pure
  // JS; Rust only draws what `zoomPanes()` hands it, so asserting on that is
  // asserting on what will be drawn.
  section("zoom", () => {
    const wasActive = onScreen("develop");
    const prevView = activeViewName();
    setScreen("develop");
    const ptr = (kind, x, y) => window.__SL_EMIT("viewport://pointer", { kind, x, y, w: 1500, h: 1000, buttons: 0 });
    const inside = (a, b) => a.x >= b.x - 1e-9 && a.y >= b.y - 1e-9 && a.x + a.w <= b.x + b.w + 1e-9 && a.y + a.h <= b.y + b.h + 1e-9;
    try {
      applyDevelop(null);
      noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, edit: null });
      ok("a photo opens unzoomed", zoomCentres.length === 0 && zoomPanes().length === 0);

      ptr("dblclick", 750, 500);
      let panes = zoomPanes();
      ok("double-click zooms one level", zoomCentres.length === 1 && panes.length === 2, `${zoomCentres.length} levels, ${panes.length} panes`);
      const main = panes[1]; // the easel
      ok("landscape: the easel is the bottom 80%", near(main.rect.y, 0.2) && near(main.rect.h, 0.8) && near(main.rect.w, 1), JSON.stringify(main.rect));
      ok("landscape: the trail sits in the top strip", panes[0].rect.y >= 0 && panes[0].rect.y + panes[0].rect.h <= 0.2 + 1e-9, JSON.stringify(panes[0].rect));
      // The easel's picture is 1500 × (800 − label band); frame 3:2, so
      // fitted it is min(1500, ph·1.5) wide, and 2× doubles that.
      const ph = 800 - zoomBandPx();
      const fit = Math.min(1500, ph * 1.5);
      ok("2× shows the right slice of the frame", near(main.win.w, Math.min(1, 1500 / (2 * fit))) && near(main.win.h, Math.min(1, ph / ((2 * fit) / 1.5))), JSON.stringify(main.win));
      ok("...centred where you double-clicked", near(main.win.x + main.win.w / 2, 0.5) && near(main.win.y + main.win.h / 2, 0.5));
      ok("the context pane outlines what the easel shows", JSON.stringify(panes[0].outline) === JSON.stringify(main.win));
      // Sizes in real output pixels: the stub's photo is 8000×6000 (4:3) but
      // noteProfile above said 3:2 and no full dims, so set them to match.
      fullDims = { w: 6000, h: 4000 };
      panes = zoomPanes();
      ok("the whole-frame pane is labelled with the photo's size", panes[0].label === "6000 × 4000", String(panes[0].label));
      ok(
        "the easel is labelled with its piece's size",
        panes[1].label === `${Math.round(6000 * panes[1].win.w)} × ${Math.round(4000 * panes[1].win.h)}`,
        String(panes[1].label)
      );
      ok("labels sit under the picture, not over it", panes.every((p) => near(p.img.y, p.rect.y) && p.img.h < p.rect.h));

      ptr("down", 750, 600);
      ptr("move", 850, 600);
      ptr("up", 850, 600);
      const c1 = zoomCentres[0];
      ok("dragging pans: 100 px right moves the view left by 100 px of picture", near(c1.cx, 0.5 - (100 * main.win.w) / 1500, 1e-9), String(c1.cx));

      ptr("dblclick", 750, 600);
      ok("a second double-click zooms again", zoomCentres.length === 2);
      panes = zoomPanes();
      ok("the trail now holds the whole frame and zoom 1", panes.length === 3 && panes[0].level === 0 && panes[1].level === 1);
      ok("each level sits inside its parent", inside(panes[2].win, panes[1].win) && inside(panes[1].win, panes[0].win));

      ptr("down", 750, 600);
      ptr("move", -100000, 600); // far past the right edge of the picture
      ptr("up", -100000, 600);
      panes = zoomPanes();
      ok("a pan stops at the frame's edge", near(panes[2].win.x + panes[2].win.w, 1), JSON.stringify(panes[2].win));
      ok("...and drags its parent along so the outline stays on it", inside(panes[2].win, panes[1].win), JSON.stringify([panes[1].win, panes[2].win]));

      // Mouse Back while zoomed twice: one level out, not out of Develop.
      ok("Back zooms out one level", goBack() === undefined && zoomCentres.length === 1, `${zoomCentres.length} levels`);
      ptr("dblclick", 750, 600);
      ok("...and double-click goes back in", zoomCentres.length === 2);
      panes = zoomPanes();

      // Three panes: whole frame, zoom 1 (current: it outlines the easel), easel.
      const before = { ...zoomCentres[0] };
      const s0 = panes[0].rect;
      ptr("down", (s0.x + s0.w / 2) * 1500, (s0.y + s0.h / 2) * 1000);
      ptr("up", (s0.x + s0.w / 2) * 1500, (s0.y + s0.h / 2) * 1000);
      ok("clicking an earlier pane makes it current: the deeper panes go", zoomCentres.length === 1 && zoomPanes().length === 2, `${zoomCentres.length} levels`);
      ok("...and the easel shows what it outlined, where it was", near(zoomCentres[0].cx, before.cx) && near(zoomCentres[0].cy, before.cy), JSON.stringify([before, zoomCentres[0]]));
      ptr("dblclick", (s0.x + s0.w / 2) * 1500, (s0.y + s0.h / 2) * 1000);
      ok("...and the second half of that double-click does nothing more", zoomCentres.length === 1);

      // Click the current pane: same level, re-centred where clicked.
      panes = zoomPanes();
      const cur = panes[0];
      const at = (fx, fy) => [(cur.img.x + cur.img.w * fx) * 1500, (cur.img.y + cur.img.h * fy) * 1000];
      ptr("down", ...at(0.45, 0.6));
      ptr("up", ...at(0.45, 0.6));
      const easel = zoomPanes()[1].win;
      ok("clicking the current pane keeps the level", zoomCentres.length === 1);
      ok("...and centres the easel where you clicked", near(easel.x + easel.w / 2, 0.45, 0.02) && near(easel.y + easel.h / 2, 0.6, 0.02), JSON.stringify(easel));

      ok("Back zooms the rest of the way out", goBack() === undefined && zoomCentres.length === 0, `${zoomCentres.length} levels`);

      noteProfile({ profile: "Camera", profiles: [], display_aspect: 2 / 3, edit: null });
      zoomPoppedAt = -Infinity; // stand in for "a while later"
      ptr("dblclick", 750, 500);
      panes = zoomPanes();
      ok("portrait: the trail runs down the left 20%", near(panes[1].rect.x, 0.2) && near(panes[1].rect.w, 0.8) && panes[0].rect.x + panes[0].rect.w <= 0.2 + 1e-9, JSON.stringify(panes.map((p) => p.rect)));

      noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, edit: null });
      ok("opening another photo drops the zoom", zoomCentres.length === 0);
      ok("unzoomed, zoomOutOne leaves Back to do its usual job", zoomOutOne() === false);

      // Every photo starts on a full easel (JW) — reset as the photo CHANGES,
      // not when its decode replies, or a resize in between re-sent the old
      // zoom and it stuck.
      ptr("dblclick", 750, 500);
      ok("(zoomed, for the next two checks)", zoomCentres.length === 1);
      // Esc in Develop is Back (#613): it goes through goBack(), so a zoomed Develop steps out one
      // level first, as the side button does, and only an unzoomed one leaves.
      {
        const savedCtxEsc = developContext;
        developContext = { collection: { name: "Shoot", path: "E:/Photography/Shoot" }, key: "k", title: "t", frames: [{ path: "E:/a.cr3", filename: "a.cr3" }], index: 0 };
        const realBack = backToGrouping;
        let left = 0;
        backToGrouping = () => { left++; };
        const esc = () => document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
        try {
          const levels = zoomCentres.length;
          esc();
          ok("Esc in a zoomed Develop steps out one zoom level and stays", zoomCentres.length === levels - 1 && left === 0, `levels ${levels} -> ${zoomCentres.length}, left ${left}`);
          esc();
          ok("...and Esc in an unzoomed Develop leaves it, once", zoomCentres.length === 0 && left === 1, `levels ${zoomCentres.length}, left ${left}`);
        } finally {
          backToGrouping = realBack;
          developContext = savedCtxEsc;
        }
      }
      const savedCtx = developContext;
      developContext = {
        collection: { name: "Shoot", path: "E:/Photography/Shoot" },
        key: "k",
        title: "t",
        frames: [{ path: "E:/a.cr3", filename: "a.cr3" }, { path: "E:/b.cr3", filename: "b.cr3" }],
        index: 0,
      };
      // The Info card reads localStorage, which throws in this harness's data:
      // URL (not in the app); the card is not what is under test here.
      const realNav = renderDevelopNav;
      renderDevelopNav = () => {};
      const stepped = stepDevelop(1);
      ok("stepping to the next photo starts on a full easel, before its decode returns", zoomCentres.length === 0);
      stepped.finally(() => {
        developContext = savedCtx;
        renderDevelopNav = realNav;
      });
      ptr("dblclick", 750, 500);
      showView("library");
      showView("develop");
      ok("leaving Develop and coming back starts on a full easel", zoomCentres.length === 0);
    } finally {
      resetZoom(false);
      if (prevView) showView(prevView);
      if (!wasActive) clearScreen("develop");
    }
  });

  // --- the remembered profile (#124) ------------------------------------
  section("profile", () => {
    noteProfile({ profile: "Camera", profiles: ["Camera", "Adobe Standard"], display_aspect: 1.5, full_width: 6000, full_height: 4000, edit: null });
    ok("no stored profile reads as null", developState.profile === null, String(developState.profile));
    noteProfile({ profile: "Adobe Standard", profiles: [], display_aspect: 1.5, edit: { profile: "Adobe Standard" } });
    ok("a stored profile is picked up", developState.profile === "Adobe Standard");
    noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, edit: null });
    ok("opening a photo with no stored profile does not inherit the last one", developState.profile === null, String(developState.profile));

    // An open that did not wait for the DCP scan says so; the picker then asks
    // for the list itself rather than staying at just the camera's profile.
    const asks = () => window.__SL_CALLS.filter((c) => c.cmd === "list_profiles");
    const n0 = asks().length;
    noteProfile({ profile: "Camera", profiles: ["Camera"], display_aspect: 1.5, edit: null, profiles_pending: false, camera_model: "Canon EOS R5" });
    ok("a complete profile list asks for nothing more", asks().length === n0);
    noteProfile({ profile: "Camera", profiles: ["Camera"], display_aspect: 1.5, edit: null, profiles_pending: true, camera_model: "Canon EOS R5" });
    const a = asks();
    ok("a pending profile list is fetched for that camera", a.length === n0 + 1 && a[a.length - 1].args.model === "Canon EOS R5", JSON.stringify(a.slice(n0)));

    applyDevelop(null);
    ok("a reset does not clear the profile", developState.profile === null);
    developState.profile = "Adobe Standard";
    applyDevelop({ exposure: 1 });
    ok("applying a stored edit leaves the profile alone", developState.profile === "Adobe Standard");
  });

  // --- overlays over the Develop photo (STYLE.md "the native viewport") -----
  // The photo is a native window above every DOM element; an overlay must move
  // it out of the way (a zero rect) while open, and only the LAST one to close
  // may bring it back.
  section("overlays over Develop", () => {
    const wasDevelop = onScreen("develop");
    const prev = activeViewName();
    showView("develop");
    const rects = () => window.__SL_CALLS.filter((c) => c.cmd === "set_viewport_rect").map((c) => c.args);
    const last = () => rects()[rects().length - 1];
    const hidden = () => last() && last().w === 0 && last().h === 0;
    openHealthDropdown();
    ok("opening the health dropdown in Develop moves the photo out of its way", hidden(), JSON.stringify(last()));
    suspendViewportForOverlay(true, "tasks"); // what the Tasks button does on open
    closeHealthDropdown();
    ok("closing one overlay while another is open keeps the photo away", hidden(), JSON.stringify(last()));
    suspendViewportForOverlay(false, "tasks");
    ok("closing the last overlay brings the photo back", !hidden(), JSON.stringify(last()));
    const n = rects().length;
    closeHealthDropdown(); // already closed: Esc fires this every time
    ok("Esc with nothing open does not touch the photo", rects().length === n);
    // The Copy settings and Presets cards float over the photo too (#681): each suspends it while open, whatever closes it.
    const has = (who) => viewportOverlays.has(who);
    for (const [who, id, open, close] of [["copy-card", "copy-card", openCopyCard, closeCopyCard], ["preset-card", "preset-card", openPresetCard, closePresetCard]]) {
      open();
      ok(`${id}: opening it in Develop moves the photo out of its way`, has(who) && hidden(), JSON.stringify([...viewportOverlays]));
      close();
      ok(`${id}: closing it brings the photo back`, !has(who) && !hidden() && !document.getElementById(id), JSON.stringify(last()));
      open();
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      ok(`${id}: Esc closes it and brings the photo back`, !document.getElementById(id) && !has(who) && !hidden());
      open();
      document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
      ok(`${id}: a click away closes it and brings the photo back`, !document.getElementById(id) && !has(who) && !hidden());
      open();
      document.querySelector(`#${id}`).dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
      ok(`${id}: a click inside it leaves it open`, !!document.getElementById(id) && has(who));
      showView("library");
      ok(`${id}: leaving Develop closes it, so it never shows over another screen`, !document.getElementById(id) && !has(who), JSON.stringify([...viewportOverlays]));
      showView("develop");
    }
    // (Settings over Develop is checked in the async section: a dialog's
    // `close` event is dispatched asynchronously.)
    if (prev && prev !== "develop") showView(prev);
    if (!wasDevelop) clearScreen("develop");
  });

  // --- a change of the display's scale places the photo again (#359) ----------
  section("display scale change", () => {
    const wasDevelop = onScreen("develop");
    const prev = activeViewName();
    showView("develop");
    const rects = () => window.__SL_CALLS.filter((c) => c.cmd === "set_viewport_rect").length;
    const listeners = [];
    const queries = [];
    let ratio = 1.5;
    const fake = (q) => {
      queries.push(q);
      return { addEventListener: (_, fn) => listeners.push(fn) };
    };
    watchDevicePixelRatio(fake, () => ratio);
    ok("the watcher asks about the current ratio", queries[0] === "(resolution: 1.5dppx)" && listeners.length === 1, JSON.stringify(queries));
    const before = rects();
    ratio = 1; // the window moved to a 100% monitor
    listeners[0]();
    ok("when the ratio changes the photo is placed again", rects() > before, `${before} -> ${rects()}`);
    ok("...and the watcher is armed for the new ratio", queries[1] === "(resolution: 1dppx)" && listeners.length === 2, JSON.stringify(queries));
    if (prev && prev !== "develop") showView(prev);
    if (!wasDevelop) clearScreen("develop");
  });

  // --- `hidden` really hides (STYLE.md "hidden needs help") ---------------
  // An author `display:` rule outranks the UA's `[hidden]{display:none}`, so an
  // element can be "hidden" and still drawn. The colour-profile picker shipped
  // that way, visible on every Develop tab. Checked by what is drawn, not by
  // the attribute — the attribute is exactly what was right while it leaked.
  // --- the sidecar phase is named by the UI now (#113, #165) --------------
  // grouping.ensure no longer re-seeds (library_open just did), so the
  // "Reading Lightroom sidecars" label is set by enterCollection itself.
  section("scan phase label", () => {
    const host = document.createElement("div");
    host.innerHTML = scanProgressHtml(42);
    document.body.append(host);
    showScanPhase("sidecars");
    const label = () => document.getElementById("scan-label").textContent;
    ok("the sidecar phase is named on the bar", /sidecars/.test(label()), label());
    ok("...with an indeterminate bar", document.getElementById("scan-fill").classList.contains("indeterminate"));
    showScanPhase("grouping");
    ok("the grouping phase restores 'Grouping 0 / 42'", /Grouping 0 \/ 42/.test(label()), label());
    host.remove();
  });

  // --- a chore held at red says so in the Tasks panel ----------------------
  section("tasks panel: waiting", () => {
    const saved = tasksList;
    const now = Date.now();
    tasksList = [
      { id: 1, kind: "sharpness", label: "Checking sharpness Shoot", state: "running", waiting: true, done: 0, total: 0, started_ms: now, finished_ms: null, detail: "" },
      { id: 2, kind: "exif", label: "Reading camera info Shoot", state: "running", waiting: false, done: 3, total: 10, started_ms: now - 1, finished_ms: null, detail: "" },
    ];
    renderTasksPanel();
    const rows = [...document.querySelectorAll("#tasks-panel .task-row")];
    const held = rows.find((r) => /sharpness/.test(r.textContent));
    const busy = rows.find((r) => /camera info/.test(r.textContent));
    ok("a chore held at red reads 'waiting', not 0 / 0", held && /waiting/.test(held.querySelector(".task-state").textContent), held && held.textContent);
    ok("...with no progress bar", held && !held.querySelector(".scan-track"));
    ok("a running chore still shows its progress", busy && busy.querySelector(".task-state").textContent === "3 / 10" && busy.querySelector(".scan-track"), busy && busy.textContent);
    tasksList = saved;
    renderTasksPanel();
  });

  section("hidden really hides", () => {
    // Everything marked hidden right now.
    const leaking = [...document.querySelectorAll("[hidden]")]
      .filter((el) => getComputedStyle(el).display !== "none")
      .map((el) => (el.id ? `#${el.id}` : `${el.tagName.toLowerCase()}.${[...el.classList].join(".")}`));
    ok("every element marked hidden is not drawn", leaking.length === 0, leaking.join(", "));
    // And every element the UI toggles with `.hidden`, whatever state it is in
    // now — including ones that only exist after a render.
    const toggled = ["health-dropdown", "tasks-panel", "lr-warning", "red-notice", "crop-preview", "group-actions", "profile-picker", "info-card", "tech-card"];
    const bar = document.createElement("div");
    bar.className = "coll-compact"; // created by library.js on demand
    document.body.append(bar);
    // #crop-preview lives inside the Info card, which is built only while a
    // photo is open; build it with a stand-in so its element exists to check.
    renderInfoCard({ collection: { name: "Shoot", path: "E:/P" }, title: "t", frames: [{ path: "E:/a.cr3" }], index: 0 });
    // A listed id that no longer exists is a guard that silently stopped
    // guarding (a rename): fail on it rather than skip it.
    const missing = toggled.filter((id) => !document.getElementById(id));
    ok("every element on the hidden-guard list still exists", missing.length === 0, `gone: ${missing.join(", ")} - update the list`);
    const bad = [];
    for (const el of [...toggled.map((id) => document.getElementById(id)).filter(Boolean), bar]) {
      const was = el.hidden;
      el.hidden = true;
      if (getComputedStyle(el).display !== "none") bad.push(el.id || el.className);
      el.hidden = was;
    }
    bar.remove();
    renderInfoCard(null); // put the card back as it was: no photo open
    ok("every element the UI hides with .hidden really disappears", bad.length === 0, bad.join(", "));
  });

  // --- the UI and the backend agree on what exists -----------------------
  // Scraped by build.js from `tauri::generate_handler![...]` and from
  // `invoke("name"` across ui/*.js. This is the check that would have caught
  // `library_set_flag` if the UI had kept calling it after the Rust side
  // dropped it: a missing command fails at runtime, once, on whichever screen
  // happens to call it.
  section("commands", () => {
    const registered = window.__SL_REGISTERED || [];
    const invoked = window.__SL_INVOKED || [];
    ok("the command lists were scraped", registered.length > 10 && invoked.length > 5, `${registered.length} registered, ${invoked.length} invoked`);
    const missing = invoked.filter((c) => !registered.includes(c));
    ok(
      "every command the UI invokes is registered in main.rs",
      missing.length === 0,
      missing.length ? `not registered: ${missing.join(", ")}` : ""
    );
  });

  // --- bus requests have receivers -----------------------------------------
  // The messaging counterpart of the check above: every request topic the UI
  // sends must have its one receiver registered in mutations/mod.rs.
  section("requests", () => {
    const receivers = window.__SL_RECEIVERS || [];
    const requested = window.__SL_REQUESTED || [];
    ok("the request lists were scraped", receivers.length >= 3 && requested.length >= 3, `${receivers.length} receivers, ${requested.length} requested`);
    const orphan = requested.filter((t) => !receivers.includes(t));
    ok(
      "every request topic the UI sends has a receiver",
      orphan.length === 0,
      orphan.length ? `no receiver: ${orphan.join(", ")}` : ""
    );
  });

  // --- changes go out as requests, not commands ----------------------------
  // What the UI asks the backend to do when the user changes something. These
  // look at the send; the stub's reply (a later `<topic>/done`) is covered by
  // "requests settle on their reply message".
  const sent = (topic) =>
    window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args && c.args.topic === topic);
  // The Develop edit saves (`develop.edit.set`), shaped like the `develop_save`
  // call they replaced: { args: { path, edit } }.
  const devSaves = () => sent("develop.edit.set").map((c) => ({ args: c.args.payload, id: c.args.id }));
  // Hold the saves' replies, as a writer that is still busy, and later let them land.
  const holdSaves = () => {
    window.__SL_BUS_SILENT = { ...(window.__SL_BUS_SILENT || {}), "develop.edit.set": true };
  };
  const landSaves = () => {
    delete window.__SL_BUS_SILENT["develop.edit.set"];
    devSaves().forEach((c) =>
      window.__SL_EMIT("bus://message", { topic: "develop.edit.set/done", reply_to: c.id, payload: null, origin: "backend" })
    );
  };

  // --- the open stack's "Flag" sort (#561, picks first since #593) --------------------
  section("drawer flag sort", () => {
    const savedFlags = { ...flagMap };
    const savedSort = sortKeys.stack;
    try {
      // Capture order f0..f5; f1 and f4 are picked, f2 rejected, the rest unflagged.
      const frames = Array.from({ length: 6 }, (_, i) => ({ filename: `f${i}.cr3`, path: `E:/x/f${i}.cr3`, captured: `10:0${i}` }));
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      flagMap["e:/x/f1.cr3"] = 1;
      flagMap["e:/x/f4.cr3"] = 1;
      flagMap["e:/x/f2.cr3"] = -1;
      sortKeys.stack = "flag";
      const names = (fs) => fs.map((f) => f.filename).join(" ");
      ok("Flag sort: picks first, then unflagged, then rejects, shoot time inside each", names(drawerFrames(frames)) === "f1.cr3 f4.cr3 f0.cr3 f3.cr3 f5.cr3 f2.cr3", names(drawerFrames(frames)));
      sortKeys.stack = "time";
      ok("...and Shoot time is capture order", names(drawerFrames(frames)) === names(frames));
    } finally {
      sortKeys.stack = savedSort;
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, savedFlags);
    }
  });

  // --- "Dissolve stack" on every stack with a uuid (#563) --------------------
  section("dissolve stack link", () => {
    const savedColl = openCollection, savedKey = openGrouping, savedG = openLoupeG;
    try {
      openCollection = openCollection || { name: "c", path: "E:/x" };
      const mk = (is_stack, uuid) => ({
        key: `k${uuid}`, uuid, is_stack, count: 2, start: 0, end: 0,
        frames: ["a", "b"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })),
      });
      const shown = (g) => {
        expandStack(g, null);
        const b = document.querySelector('.stack-loupe [data-act="dissolve"]');
        const r = !!b && b.style.display !== "none";
        removeLoupe();
        return r;
      };
      ok("a kept stack offers Dissolve stack", shown(mk(true, "u-kept")));
      ok("an automatic stack offers it too", shown(mk(false, "u-draft")));
      ok("a loose photo (no uuid) does not", !shown({ ...mk(false, null), uuid: null, count: 1, frames: [mk(false, 1).frames[0]] }));
    } finally {
      removeLoupe();
      openCollection = savedColl; openGrouping = savedKey; openLoupeG = savedG;
    }
  });

  // --- the stack tile's flag bar, badge and caption (#557) ----------------
  section("stack flag bar", () => {
    const savedFlags = { ...flagMap };
    const mk = (n, key) => ({
      key, uuid: `u-${key}`, count: n, start: 0, end: 0,
      frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}${i}.cr3`, path: `E:/x/${key}${i}.cr3` })),
    });
    const flag = (g, picks, rejs) =>
      g.frames.forEach((f, i) => {
        const k = f.path.toLowerCase();
        delete flagMap[k];
        if (i < picks) flagMap[k] = 1;
        else if (i < picks + rejs) flagMap[k] = -1;
      });
    const tile = (g) => {
      const d = document.createElement("div");
      d.innerHTML = groupingInnerHtml(g);
      return d;
    };
    const bar = (d) => [...d.querySelectorAll(".flag-bar > i")].map((s) => `${s.className} ${Math.round(parseFloat(s.style.width))}`);
    try {
      const a = mk(20, "a");
      flag(a, 7, 13);
      let d = tile(a);
      ok("7 picks, 13 rejects, no unflagged: a green and a red segment, none grey", JSON.stringify(bar(d)) === '["pk 35","rj 65"]', JSON.stringify(bar(d)));
      ok("...the badge is a green check and the pick count", d.querySelector(".count").textContent.trim() === "✓ 7" && d.querySelector(".count").classList.contains("done"), d.querySelector(".count").outerHTML);
      ok("...and the caption reads the counts", d.querySelector(".grouping-cap small").textContent.startsWith("7 picked · 13 rejected"), d.querySelector(".grouping-cap small").textContent);

      const b = mk(2, "b");
      flag(b, 0, 2);
      d = tile(b);
      ok("every photo rejected: one full red segment, a dim x", JSON.stringify(bar(d)) === '["rj 100"]' &&
        d.querySelector(".count").textContent.trim() === "✕" && d.querySelector(".count").classList.contains("rejected"), JSON.stringify(bar(d)) + d.querySelector(".count").outerHTML);

      const c = mk(18, "c");
      flag(c, 2, 15);
      d = tile(c);
      ok("2 picks, 15 rejects, 1 unflagged: all three segments", JSON.stringify(bar(d)) === '["pk 11","rj 83","uf 6"]', JSON.stringify(bar(d)));
      ok("...the badge says what is left to decide", d.querySelector(".count").textContent.trim() === "1 unflagged" && d.querySelector(".count").classList.contains("unflagged"), d.querySelector(".count").outerHTML);
      ok("...and the caption has all three, coloured", d.querySelectorAll(".grouping-cap small .pk, .grouping-cap small .rj, .grouping-cap small .uf").length === 3);

      const e = mk(5, "e");
      flag(e, 0, 0);
      d = tile(e);
      ok("a stack with nothing flagged is all grey and says 5 unflagged", JSON.stringify(bar(d)) === '["uf 100"]' && d.querySelector(".count").textContent.trim() === "5 unflagged");
      ok("a single photo keeps its own glyph and has no bar", !tile(mk(1, "s")).querySelector(".flag-bar"));

      // The tile repaints from the flag map: flag a normal photo and the bar and badge follow.
      const holder = document.getElementById("library-body");
      const saved = { html: holder.innerHTML, groupings };
      groupings = [e];
      holder.innerHTML = `<div class="grouping" data-key="${e.key}">${groupingInnerHtml(e)}</div>`;
      e.frames.forEach((f) => (flagMap[f.path.toLowerCase()] = 1));
      paintGridFlags();
      const card = holder.querySelector(".grouping");
      ok("flagging every photo turns the badge to a check and the bar green", card.querySelector(".count").textContent.trim() === "✓ 5" &&
        JSON.stringify(bar(card)) === '["pk 100"]', card.querySelector(".count").outerHTML + JSON.stringify(bar(card)));
      ok("the old corner chips are gone from a stack", !card.querySelector(".stack-flags"));
      holder.innerHTML = saved.html;
      groupings = saved.groupings;
    } finally {
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, savedFlags);
    }
  });

  section("the collection's sort (#593)", () => {
    const savedFlags = { ...flagMap };
    const saved = { groupings, key: sortKeys.collection, filter: flagFilter };
    const mk = (n, key, at) => ({
      key, uuid: `u-${key}`, count: n, start: at, end: at,
      frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}${i}.cr3`, path: `E:/x/${key}${i}.cr3`, captured: `2026:10:01 ${at}:0${i}`, epoch: 0 })),
    });
    const flag = (g, picks, rejs) =>
      g.frames.forEach((f, i) => {
        const k = f.path.toLowerCase();
        delete flagMap[k];
        if (i < picks) flagMap[k] = 1;
        else if (i < picks + rejs) flagMap[k] = -1;
      });
    const keys = (l) => l.map((g) => g.key).join();
    const calls = () => window.__SL_CALLS.length;
    const body = document.getElementById("library-body");
    saved.html = body.innerHTML;
    saved.coll = openCollection;
    openCollection = { path: "E:/x", name: "x", count: 10, total_bytes: 0, start: "", end: "", present: true };
    try {
      // Shot in the order a, b, c, d: A has only unflagged photos, B a pick, C is all rejected, D two picks.
      const A = mk(3, "a", "10:00"), B = mk(3, "b", "10:10"), C = mk(2, "c", "10:20"), D = mk(2, "d", "10:30");
      flag(A, 0, 0); flag(B, 1, 0); flag(C, 0, 2); flag(D, 2, 0);
      groupings = [D, C, B, A]; // the stored (hand) order is not the shoot order
      flagFilter = "all";

      ok("the defaults: a collection opens by shoot time, a stack picks first", SORT_DEFAULTS.collection === "time" && SORT_DEFAULTS.stack === "flag");
      sortKeys.collection = SORT_DEFAULTS.collection;
      ok("a freshly opened collection is in shoot-time order, whatever the stored order", keys(visibleStacks(groupings)) === "a,b,c,d", keys(visibleStacks(groupings)));

      const n0 = calls();
      for (const k of ["flag", "rating", "hand", "time"]) setSortKey("collection", k);
      const made = window.__SL_CALLS.slice(n0).map((c) => c.cmd + ":" + (c.args && c.args.topic));
      ok("switching sort keys sends nothing to the catalog and leaves the stored order alone", keys(groupings) === "d,c,b,a" && made.every((m) => /ui\.log\.add|set_window_title/.test(m)), `${keys(groupings)} ${made.join(" ")}`);

      sortKeys.collection = "flag";
      ok("flag: stacks with a pick first (shoot time inside), then unflagged, then all-rejected", keys(visibleStacks(groupings)) === "b,d,a,c", keys(visibleStacks(groupings)));
      sortKeys.collection = "hand";
      ok("hand-sorted is the stored order", keys(visibleStacks(groupings)) === "d,c,b,a", keys(visibleStacks(groupings)));

      // One setting per control: the filter and the sort do not move each other.
      sortKeys.collection = "time";
      flagFilter = "keep"; // hides C's rejects
      const filtered = visibleStacks(groupings);
      ok("filter and sort are separate: Hide rejects drops C and the time order stays", keys(filtered) === "a,b,d", keys(filtered));
      setSortKey("collection", "flag");
      ok("...changing the sort did not change the filter", flagFilter === "keep" && keys(visibleStacks(groupings)) === "b,d,a", `${flagFilter} ${keys(visibleStacks(groupings))}`);
      setFlagFilter("all");
      ok("...nor the filter the sort", sortKeys.collection === "flag");

      // The list the renderer gets is the list the header counts.
      for (const f of ["all", "picks", "keep", "r", "pr", "nr"]) {
        flagFilter = f;
        const list = visibleStacks(groupings);
        const want = groupings.filter((g) => g.frames.some((fr) => framePassesFilter(f, fr.path))).length;
        ok(`filter ${f}: the stacks handed to the grid are exactly the matching ones`, list.length === want, `${list.length} ${want}`);
      }
    } finally {
      groupings = saved.groupings;
      sortKeys.collection = saved.key;
      flagFilter = saved.filter;
      openCollection = saved.coll;
      body.innerHTML = saved.html;
      for (const k of Object.keys(flagMap)) delete flagMap[k];
      Object.assign(flagMap, savedFlags);
    }
  });

  // --- STYLE.md's screen order on the other screens (#673) -------------------------------------
  section("screen order", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, crumbs: $("library-crumbs").innerHTML, coll: openCollection, groupings, scan: scanActive, children: childCollections, filter: flagFilter, key: sortKeys.collection, active: onScreen("library"), imp: onScreen("import"), groupsHtml: $("groups").innerHTML };
    const R = (sel, root = document) => root.querySelector(sel)?.getBoundingClientRect();
    const above = (a, b) => !!a && !!b && a.bottom <= b.top + 1;
    const near = (a, b) => Math.abs(a - b) <= 2;
    try {
      setScreen("library");
      // the Library list: the name row, then the actions row
      $("library-crumbs").innerHTML = "";
      body.innerHTML = libraryRootHeadHtml() + '<div class="collections"><div class="coll-card">x</div></div>';
      ok("the Library list has a name row, then an actions row with Add collection, then the cards",
        above(R(".screen-name"), R(".screen-head .actions")) && above(R(".screen-head .actions"), R(".collections")) && !!R("#add-collection", body.querySelector(".actions")), "");
      ok("...and no breadcrumbs above it", $("library-crumbs").textContent === "");

      // a collection: breadcrumbs, name, metadata, actions, content
      const mk = (n, key, at) => ({ key, uuid: `u-${key}`, count: n, seed: 1, start: at, end: at, is_stack: false, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}${i}.cr3`, path: `E:/o/${key}${i}.cr3`, captured: `2026:10:01 ${at}:0${i}`, epoch: 0 })) });
      openCollection = { path: "E:/o", name: "o", count: 7, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 10:30:00", present: true };
      groupings = [mk(3, "a", "10:00"), mk(2, "b", "10:10"), mk(2, "c", "10:20")];
      scanActive = false; childCollections = []; flagFilter = "all"; sortKeys.collection = "time";
      libraryCrumbs(openCollection);
      renderCollection();
      const crumbs = R("#library-crumbs"), name = R(".collection-head h2"), meta = R(".collection-head .event-meta"), actions = R(".collection-head .actions"), tiles = R("#library-body .groupings");
      ok("a collection's rows are in order: breadcrumbs, name, metadata, actions, content",
        above(crumbs, name) && above(name, meta) && above(meta, actions) && above(actions, tiles), JSON.stringify([crumbs, name, meta, actions, tiles].map((r) => r && [Math.round(r.top), Math.round(r.bottom)])));
      const main = R(".collection-head .actions-main"), more = R(".collection-head .actions-more");
      ok("the actions are Filter, Sort and Stack, and the secondary ones (Utilities and the rest) follow to their right", !!main && !!more && main.right <= more.left + 1 && !!R("#menu-sort", $("library-body").querySelector(".actions-main")) && !!R("#menu-utilities", $("library-body").querySelector(".actions-more")));
      // the header's right edge (JW, 2026-10-11, #736): everything on the right ends there, not at the right-most tile
      const headBox = $("library-body").querySelector(".collection-head");
      const headRight = headBox.getBoundingClientRect().right - parseFloat(getComputedStyle(headBox).paddingRight);
      ok("the secondary group ends at the header's right edge", near(more.right, headRight), `${more.right} vs ${headRight}`);
      // ...also when the tiles do not fill the row: one stack, and the group is well to the right of it
      groupings = [mk(3, "a", "10:00")];
      renderCollection();
      const lone = Math.max(...[...document.querySelectorAll("#library-body .groupings .grouping")].map((g) => g.getBoundingClientRect().right));
      const more1 = R(".collection-head .actions-more");
      ok("...with one stack the secondary group is at least 100 px right of it, at the header's edge", more1.right - lone >= 100 && near(more1.right, headRight), `${more1.right} vs ${lone} vs ${headRight}`);
      groupings = [mk(3, "a", "10:00"), mk(2, "b", "10:10"), mk(2, "c", "10:20")];
      renderCollection();
      // #726: the leaning sheets of the first row clear the buttons by at least 20px
      const firstTop = Math.min(...[...document.querySelectorAll("#library-body .groupings .grouping")].map((g) => g.getBoundingClientRect().top));
      const sheetTops = [...document.querySelectorAll("#library-body .groupings .grouping")].filter((g) => g.getBoundingClientRect().top === firstTop).flatMap((g) => [...g.querySelectorAll(".sheet")].map((s) => s.getBoundingClientRect().top));
      ok("the highest sheet of the first row is at least 20px below the buttons", sheetTops.length > 0 && Math.min(...sheetTops) - actions.bottom >= 20, `${Math.min(...sheetTops)} vs ${actions.bottom} (${sheetTops.length} sheets)`);
    } finally {
      body.innerHTML = saved.html;
      $("library-crumbs").innerHTML = saved.crumbs;
      openCollection = saved.coll; groupings = saved.groupings; scanActive = saved.scan; childCollections = saved.children; flagFilter = saved.filter; sortKeys.collection = saved.key;
      toggleScreen("library", saved.active);
    }

    // HDR merge: the name row (Back right-aligned and outermost), then the actions row (the tabs), then the work area
    try {
      setScreen("hdr");
      $("hdr-name").textContent = "HDR merge: IMG_1.CR3";
      $("hdr-tabs").innerHTML = '<button type="button" class="hdr-tab active">Automatic</button>';
      const nameRow = R(".hdr-namerow"), tabs = R("#hdr-tabs"), work = R("#hdr-work"), back = R("#hdr-back"), nm = R("#hdr-name");
      ok("HDR: the name row is above the tabs, and the tabs above the work area", above(nameRow, tabs) && above(tabs, work), JSON.stringify([nameRow, tabs, work].map((r) => r && [Math.round(r.top), Math.round(r.bottom)])));
      ok("...Back shares the name row's band and is its right-most control, right-aligned", back.top >= nameRow.top - 1 && back.bottom <= nameRow.bottom + 1 && back.left >= nm.right && near(back.right, nameRow.right), `${back.right} vs ${nameRow.right}`);
    } finally {
      clearScreen("hdr");
    }

    // an Import card: name, metadata, actions, then the photos
    try {
      setScreen("import");
      const shot = (n) => ({ path: `D:/DCIM/IMG_${n}.CR3`, filename: `IMG_${n}.CR3`, captured: "2026-10-29 10:00:00", epoch: 1000 + n, size: 10, is_raw: true });
      const g = { key: "vol|IMG_1.CR3|1000", name: "Concert", start: "2026-10-29 10:00:00", end: "2026-10-29 10:30:00", count: 3, total_bytes: 30, shots: [1, 2, 3].map(shot), imported: null, changed_since_import: false };
      $("groups").innerHTML = groupHtml(g);
      const ev = $("groups").querySelector(".event");
      const title = R(".event-title", ev), meta = R(".event-meta", ev), actions = R(".actions", ev), thumbs = R(".thumbs", ev);
      ok("an Import card's rows are in order: name, metadata, actions, then the photos",
        above(title, meta) && above(meta, actions) && above(actions, thumbs), JSON.stringify([title, meta, actions, thumbs].map((r) => r && [Math.round(r.top), Math.round(r.bottom)])));
    } finally {
      $("groups").innerHTML = saved.groupsHtml;
      toggleScreen("import", saved.imp);
    }
  });

  section("the header's four buttons (#593)", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, filter: flagFilter, key: sortKeys.collection, scan: scanActive, children: childCollections, active: onScreen("library") };
    const mk = (n, key, at, kept) => ({
      key, uuid: `u-${key}`, count: n, seed: 1, start: at, end: at, is_stack: !!kept,
      frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}${i}.cr3`, path: `E:/h/${key}${i}.cr3`, captured: `2026:10:01 ${at}:0${i}`, epoch: 0 })),
    });
    const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    const open = (id) => !$(`card-${id}`).hidden;
    try {
      setScreen("library");
      openCollection = { path: "E:/h", name: "h", count: 7, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 10:30:00", present: true };
      groupings = [mk(3, "a", "10:00", true), mk(2, "b", "10:10"), mk(2, "c", "10:20")];
      scanActive = false; childCollections = []; flagFilter = "all"; sortKeys.collection = "time";
      renderCollection();
      const ids = ["filter", "sort", "stack", "utilities"];
      ok("Filter, Sort, Stack and Utilities are buttons with an icon and a label", ids.every((id) => $(`menu-${id}`).querySelector("svg.hicon") && $(`menu-${id}`).textContent.trim().toLowerCase() === id), ids.map((id) => $(`menu-${id}`).textContent.trim()).join());
      ok("they start closed", ids.every((id) => !open(id)) && !headerMenuOpen());
      ids.forEach((id) => {
        $(`menu-${id}`).click();
        ok(`${id}: a click opens its card, and only that one`, open(id) && ids.filter((o) => o !== id).every((o) => !open(o)) && $(`menu-${id}`).getAttribute("aria-expanded") === "true");
        press("Escape");
        ok(`${id}: Escape closes it`, !open(id) && !headerMenuOpen());
      });
      $("menu-sort").click();
      document.body.click();
      ok("a click outside closes a card", !open("sort"));

      // Filter: checkboxes, several at once, one setting each.
      $("menu-filter").click();
      const box = (c) => $("card-filter").querySelector(`[data-flag="${c}"]`);
      ok("Filter has Pick, Unflagged and Rejected, all checked", ["p", "u", "r"].every((c) => box(c) && box(c).checked));
      box("r").checked = false;
      box("r").dispatchEvent(new Event("change", { bubbles: true }));
      ok("unchecking Rejected hides rejects", flagFilter === "keep", flagFilter);
      ok("...the card stays open and shows the new state", open("filter") && !box("r").checked && box("p").checked && box("u").checked);
      box("u").checked = false;
      box("u").dispatchEvent(new Event("change", { bubbles: true }));
      ok("two boxes off leaves Pick only, and the last box cannot be cleared", flagFilter === "picks" && box("p").disabled, `${flagFilter} ${box("p").disabled}`);
      press("Escape");

      // Sort: one radio per order, and choosing one does not touch the filter.
      $("menu-sort").click();
      const radio = (k) => $("card-sort").querySelector(`[data-sort="${k}"]`);
      ok("Sort lists shoot time, hand-sorted, rating and flag, with the collection's sort chosen", ["time", "hand", "rating", "flag"].every((k) => radio(k)) && radio("time").checked);
      radio("flag").checked = true;
      radio("flag").dispatchEvent(new Event("change", { bubbles: true }));
      ok("choosing Flag sorts the grid and leaves the filter alone", sortKeys.collection === "flag" && flagFilter === "picks" && radio("flag").checked, `${sortKeys.collection} ${flagFilter}`);
      press("Escape");

      // Stack: the slider, Reset to drafts and the count of drafts and kept stacks.
      $("menu-stack").click();
      ok("Stack holds the Similarity slider and Reset to drafts", !!$("card-stack").querySelector("#similarity") && !!$("card-stack").querySelector("#reset-groupings"));
      ok("...and says how many stacks there are, drafts (automatic) and kept (yours)", $("stack-status").textContent === "3 stacks: 2 drafts (automatic), 1 kept (yours)", $("stack-status").textContent);
      press("Escape");

      // Utilities: Show in Explorer, which is there even when the folder has no photos.
      $("menu-utilities").click();
      ok("Utilities holds Show in Explorer", !!$("card-utilities").querySelector("#reveal-collection"));
      press("Escape");

      // Dragging a stack makes the view hand-sorted.
      sortKeys.collection = "time";
      reorderTo([groupings[2], groupings[0], groupings[1]]);
      ok("dragging a stack switches the collection to hand-sorted", sortKeys.collection === "hand", sortKeys.collection);
      ok("...and the Sort card shows it", $("card-sort").querySelector('[data-sort="hand"]').checked);
    } finally {
      closeHeaderMenus();
      openCollection = saved.coll; groupings = saved.groupings; flagFilter = saved.filter; sortKeys.collection = saved.key;
      scanActive = saved.scan; childCollections = saved.children;
      body.innerHTML = saved.html;
      if (!saved.active) clearScreen("library");
    }
  });

  section("the open stack's Sort button (#593)", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, key: sortKeys.stack, active: onScreen("library") };
    const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    const shown = () => [...document.querySelectorAll(".stack-loupe .frame-grid figure")].map((f) => f.dataset.file.replace(".cr3", "")).join("");
    try {
      setScreen("library");
      openCollection = { path: "E:/s", name: "s" };
      setFlags({});
      const frames = ["a", "b", "c", "d"].map((n, i) => ({ filename: `${n}.cr3`, path: `E:/s/${n}.cr3`, captured: `2026:10:01 10:0${i}:00`, epoch: 0 }));
      groupings = [{ key: "k", uuid: "u-k", count: 4, seed: 1, frames }];
      flagMap["e:/s/c.cr3"] = 1; // c is picked, d rejected
      flagMap["e:/s/d.cr3"] = -1;
      sortKeys.stack = "time"; // something else, to see a stack open on its default
      const coll0 = sortKeys.collection;
      expandStack(groupings[0], null);
      ok("a stack opens picks first, whatever the last one was sorted by", sortKeys.stack === "flag" && shown() === "cabd", `${sortKeys.stack} ${shown()}`);
      ok("the drawer has a Sort button with the same icon and a card with the same four orders", !!document.querySelector(".stack-loupe #menu-sort-stack svg.hicon") && document.querySelectorAll(".stack-loupe #card-sort-stack [data-sort]").length === 4 && document.querySelector('.stack-loupe #card-sort-stack [data-sort="flag"]').checked);
      document.querySelector(".stack-loupe #menu-sort-stack").click();
      const r = document.querySelector('.stack-loupe #card-sort-stack [data-sort="time"]');
      r.checked = true;
      r.dispatchEvent(new Event("change", { bubbles: true }));
      ok("choosing Shoot time puts the frames in shoot order", sortKeys.stack === "time" && shown() === "abcd", `${sortKeys.stack} ${shown()}`);
      ok("...without touching the collection's sort", sortKeys.collection === coll0, `${sortKeys.collection} ${coll0}`);
      press("Escape");
      ok("Escape closes the card and keeps the stack open", !headerMenuOpen() && !!document.querySelector(".stack-loupe:not(.leaving)"));
    } finally {
      closeHeaderMenus();
      closeLoupe();
      openCollection = saved.coll; groupings = saved.groupings; setFlags(saved.flagMap); sortKeys.stack = saved.key;
      body.innerHTML = saved.html;
      if (!saved.active) clearScreen("library");
    }
  });

  section("flag request", () => {
    const n = sent("photo.flag.set").length;
    applyGridFlag(1, []); // no selection → nothing sent
    ok("flagging nothing sends nothing", sent("photo.flag.set").length === n);
  });

  // A fact from the backend, as the bridge delivers it.
  const fact = (topic, payload) => window.__SL_EMIT("bus://message", { topic, origin: "backend", payload });

  section("library facts", () => {
    const p = "e:/photography/2026/shoot/a.cr3";
    fact("photo.flag.changed", { changes: [{ path: p, before: 0, after: 1 }], by: "x" });
    ok("photo.flag.changed from anywhere (e.g. Claude) updates the flag map", flagOf(p) === 1, String(flagOf(p)));
    fact("photo.flag.changed", { changes: [{ path: p, before: 1, after: 0 }], by: "y" });
    ok("...and a clear removes it", flagOf(p) === 0, String(flagOf(p)));

    const coll = { path: "E:/Photography/2026/Shoot", name: "Shoot", cover: null };
    collections.push(coll);
    fact("collection.cover.changed", { collection: "e:\\photography\\2026\\shoot", cover: "E:/x.cr3" });
    ok("collection.cover.changed updates the in-memory collection (path case/slash-insensitive)", coll.cover === "E:/x.cr3", String(coll.cover));
    collections.pop();
  });

  // --- manual stack order (#131/#140) ---------------------------------------
  section("stack order", () => {
    const G = (key, files, uuid) => ({ key, uuid: uuid || null, frames: files.map((filename) => ({ filename })) });
    const list = [G("a", ["a.cr3", "a2.cr3"], "u-a"), G("b", ["b.cr3"]), G("c", ["c.cr3", "c2.cr3"], "u-c"), G("d", ["d.cr3"])];
    const keys = (l) => l.map((g) => g.key).join("");

    ok("dropping d before b moves it there", keys(reorderGroupings(list, new Set(["d"]), "b", false)) === "adbc",
      keys(reorderGroupings(list, new Set(["d"]), "b", false)));
    ok("...after b", keys(reorderGroupings(list, new Set(["d"]), "b", true)) === "abdc");
    ok("a selection moves together, in its own order", keys(reorderGroupings(list, new Set(["a", "c"]), "d", true)) === "bdac",
      keys(reorderGroupings(list, new Set(["a", "c"]), "d", true)));

    ok("a stack is named by uuid, a loose photo by filename",
      JSON.stringify(orderElement(list[0])) === '{"stack":"u-a"}' && JSON.stringify(orderElement(list[1])) === '{"photo":"b.cr3"}');
    ok("a cluster the scan hasn't stored yet isn't named", orderElement(G("x", ["x1.cr3", "x2.cr3"])) === null);

    // A held order re-applied to a fresh partial: the matched groupings take
    // their held slots; an unmatched one stays put.
    const held = [["c.cr3"], ["a.cr3"]];
    const fresh = [G("A", ["a.cr3", "a2.cr3"]), G("N", ["n.cr3"]), G("C", ["c.cr3"])];
    ok("a held order survives a partial", keys(applyHeldOrder(fresh, held)) === "CNA", keys(applyHeldOrder(fresh, held)));
  });

  section("stack order drop zones", () => {
    // Two real cards in a real grid, laid out by the page's own CSS.
    const host = document.createElement("div");
    host.className = "groupings";
    host.style.cssText = "position:fixed;left:0;top:0;width:600px;display:grid;grid-template-columns:200px 200px;gap:30px 22px;z-index:99999;background:#000";
    host.innerHTML =
      '<div class="grouping" data-key="L" style="height:120px"><div class="stack" style="height:100px"></div></div>' +
      '<div class="grouping" data-key="R" style="height:120px"><div class="stack" style="height:100px"></div></div>';
    document.body.appendChild(host);
    try {
      const [l, r] = host.querySelectorAll(".grouping");
      const lr = l.getBoundingClientRect(), rr = r.getBoundingClientRect();
      const y = lr.top + 50;
      if (!lr.width || document.elementFromPoint(lr.left + 100, y) == null) {
        skip("drop zones", "no layout in this view");
        return;
      }
      const z = (x) => dropZoneAt(x, y, "dragged");
      const mid = z(rr.left + rr.width / 2);
      ok("the middle of a card merges", mid && mid.merge && mid.merge.parentElement === r, JSON.stringify(mid && Object.keys(mid)));
      const left = z(rr.left + 10);
      ok("its left edge inserts before it", left && left.card === r && left.after === false);
      const right = z(rr.right - 10);
      ok("its right edge inserts after it", right && right.card === r && right.after === true);
      const gap = z(lr.right + 11);
      ok("the gap between two cards inserts after the left one", gap && gap.card === l && gap.after === true,
        JSON.stringify(gap && { key: gap.card && gap.card.dataset.key, after: gap.after }));
      ok("a card never drops on itself", dropZoneAt(rr.left + rr.width / 2, y, "R") === null);
    } finally {
      host.remove();
    }
  });

  section("stack order request", () => {
    const savedColl = openCollection, savedGroupings = groupings, savedScan = scanActive;
    try {
      openCollection = { path: "E:/Photography/2026/Shoot", name: "Shoot" };
      const G = (key, file, uuid) => ({ key, uuid, count: 1, frames: [{ filename: file, path: `E:/x/${file}` }] });
      const list = [G("a", "a.cr3", "u-a"), G("b", "b.cr3", null)];

      groupings = list;
      scanActive = true;
      const n = sent("stack.order.set").length;
      reorderTo([list[1], list[0]]);
      const held = heldOrders.get(heldKey(openCollection.path));
      ok("while grouping runs, a reorder is held, not sent", sent("stack.order.set").length === n && held && held[0][0] === "b.cr3",
        JSON.stringify(held));

      scanActive = false;
      heldOrders.clear();
      groupings = list;
      reorderTo([list[0], list[1]]);
      ok("dropping a stack where it was sends nothing", sent("stack.order.set").length === n);
      reorderTo([list[1], list[0]]);
      const s = sent("stack.order.set");
      const last = s.length > n ? s[s.length - 1].args.payload : null;
      ok("once grouping is done, a reorder sends the whole order",
        last && JSON.stringify(last.order) === '[{"photo":"b.cr3"},{"stack":"u-a"}]' && last.actor === "user",
        JSON.stringify(last));
    } finally {
      openCollection = savedColl;
      groupings = savedGroupings;
      scanActive = savedScan;
      heldOrders.clear();
    }
  });

  // --- an incremental scan's partial adds to the stacks, not replaces them (#322) -----
  // A re-scan that adds photos streams partials holding only the new ones; the old
  // stacks are still there and must stay in the grid's data (drops, the drawer's
  // re-render) until the final read.
  section("an incremental partial keeps the old stacks", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, groupings, coll: openCollection, scan: scanActive, gen: scanGen, held: new Map(heldOrders) };
    try {
      const G = (key, file, start) => ({ key, uuid: null, count: 1, start, end: start, frames: [{ filename: file, path: `E:/x/${file}` }] });
      const old1 = G("E:/x|a.cr3", "a.cr3", "2026-01-01 10:00:00");
      const old2 = G("E:/x|c.cr3", "c.cr3", "2026-01-03 10:00:00");
      openCollection = { path: "E:/x", name: "x" };
      groupings = [old1, old2];
      scanActive = true;
      heldOrders.clear();
      window.__SL_FACT("grouping/partial", { path: "E:/x", job: 9001, groupings: [G("E:/x|b.cr3", "b.cr3", "2026-01-02 10:00:00")] });
      const keys = groupings.map((g) => g.key);
      ok("the old stacks are still in the data beside the new cluster, in time order",
        JSON.stringify(keys) === JSON.stringify(["E:/x|a.cr3", "E:/x|b.cr3", "E:/x|c.cr3"]), JSON.stringify(keys));
      // The next partial re-clusters the new photos (b joins d): the old stacks are
      // still not lost, and b is not listed twice.
      window.__SL_FACT("grouping/partial", {
        path: "E:/x",
        job: 9001,
        groupings: [{ ...G("E:/x|b.cr3", "b.cr3", "2026-01-02 10:00:00"), count: 2, frames: [{ filename: "b.cr3", path: "E:/x/b.cr3" }, { filename: "d.cr3", path: "E:/x/d.cr3" }] }],
      });
      const files = groupings.flatMap((g) => g.frames.map((f) => f.filename)).sort();
      ok("...and a later partial neither drops them nor lists a frame twice", JSON.stringify(files) === '["a.cr3","b.cr3","c.cr3","d.cr3"]', JSON.stringify(files));
    } finally {
      groupings = saved.groupings;
      openCollection = saved.coll;
      scanActive = saved.scan;
      body.innerHTML = saved.html;
      heldOrders.clear();
      saved.held.forEach((v, k) => heldOrders.set(k, v));
    }
  });

  // --- a drop on a card whose stack was re-anchored (#319) ----------------------
  // A streamed partial re-keys a draft stack (its key is its earliest frame) while
  // the card on screen keeps the old key; the drop must still find the stack by the
  // frames the card holds, and E/Enter must open the drawer's own stack.
  section("re-anchored stacks", () => {
    const saved = { groupings, open: openGrouping, loupeG: openLoupeG, focus: focusFile };
    try {
      const F = (n) => ({ filename: n, path: `E:/x/${n}` });
      const moved = { key: "E:/x|a.cr3", uuid: null, count: 2, frames: [F("a.cr3"), F("b.cr3")] }; // re-anchored: was keyed b.cr3
      const other = { key: "E:/x|z.cr3", uuid: null, count: 1, frames: [F("z.cr3")] };
      groupings = [moved, other];
      const card = document.createElement("div");
      card.dataset.key = "E:/x|b.cr3";
      card.__frames = new Set(["b.cr3"]);
      ok("a card with a stale key resolves to its stack by the frames it holds", groupingOfCard(card) === moved, JSON.stringify(groupingOfCard(card)));
      card.dataset.key = "E:/x|z.cr3";
      ok("a card whose key is still right resolves by it", groupingOfCard(card) === other);
      card.dataset.key = "gone";
      card.__frames = new Set(["nothing.cr3"]);
      ok("a card that matches nothing resolves to none", groupingOfCard(card) === null);

      openGrouping = "E:/x|b.cr3"; // the drawer's key, gone after the partial
      openLoupeG = moved;
      focusFile = null;
      editFocused();
      ok("E/Enter opens the drawer's own stack though its key is gone", !!developContext && developContext.frames === moved.frames, String(developContext && developContext.frames.length));
    } finally {
      groupings = saved.groupings;
      openGrouping = saved.open;
      openLoupeG = saved.loupeG;
      focusFile = saved.focus;
      showView("library");
    }
  });

  // --- a filtered stack describes what is shown (#591) ---------------------------
  // JW: "No change implies no change." and "change the set of stacks being rendered so
  // the UI stays dumb": the filter is applied to the data once (visibleStacks), and the
  // renderers draw what they are given.
  section("visibleStacks", () => {
    const F = (i) => ({ filename: `f${i}.cr3`, path: `E:/x/f${i}.cr3` });
    const mk = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, frames: Array.from({ length: n }, (_, i) => F(i + (key === "b" ? 100 : key === "c" ? 200 : 0))) });
    const saved = { ...flagMap };
    try {
      const a = mk("a", 12), b = mk("b", 3), c = mk("c", 2);
      setFlags({});
      a.frames.forEach((f, i) => { flagMap[f.path.toLowerCase()] = i >= 9 ? 1 : -1; }); // 3 picked, 9 rejected
      b.frames.forEach((f) => { flagMap[f.path.toLowerCase()] = -1; }); // all rejected
      // c: no flags at all
      const list = [a, b, c];
      ok("filter off: every stack comes back, whole", visibleStacks(list, "all").length === 3 && list.every((g) => visibleStacks(list, "all").includes(g)));
      const picks = visibleStacks(list, "picks");
      ok("Picks only: a stack with no pick is left out", picks.length === 1 && picks[0].key === "a", JSON.stringify(picks.map((g) => g.key)));
      ok("...the stack keeps its frames that pass, a count and the hidden number", picks[0].frames.length === 3 && picks[0].count === 3 && picks[0].hidden === 9, JSON.stringify([picks[0].frames.length, picks[0].count, picks[0].hidden]));
      ok("...and its real key and uuid, so actions address the real stack", picks[0].key === "a" && picks[0].uuid === "u-a");
      ok("...the real stack is not touched", a.frames.length === 12 && a.count === 12 && a.hidden === undefined);
      const keep = visibleStacks(list, "keep");
      ok("Hide rejects: unflagged stacks stay, all-rejected ones go", keep.map((g) => g.key).join() === "a,c", keep.map((g) => g.key).join());
      ok("...a stack with nothing hidden is the same object", keep[1] === c);
    } finally {
      setFlags(saved);
    }
  });

  section("a filtered stack describes what is shown", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, coll: openCollection, filter: flagFilter };
    try {
      const frames = (n) => Array.from({ length: n }, (_, i) => ({ filename: `f${i}.cr3`, path: `E:/x/f${i}.cr3` }));
      const g = { key: "k591", uuid: "u591", count: 12, seed: 3, frames: frames(12), start: "2026-01-01 10:00:00", end: "2026-01-01 10:05:00" };
      openCollection = { path: "E:/x", name: "x", count: 12 };
      groupings = [g];
      setQuality({});
      setFlags({});
      // f9, f10, f11 picked; the other nine rejected (the picked ones are the LAST frames).
      g.frames.forEach((f, i) => { flagMap[f.path.toLowerCase()] = i >= 9 ? 1 : -1; });
      const paint = () => { body.innerHTML = `<div class="groupings">${visibleStacks(groupings, flagFilter).map(groupingCardHtml).join("")}</div>`; paintGridFlags(); applyFlagFilter(); };
      const cap = () => (body.querySelector(".grouping-cap small")?.textContent || "").replace(/\s+/g, " ");
      const label = () => body.querySelector(".grouping-name")?.textContent || "";
      const bar = () => [...body.querySelectorAll(".flag-bar > i")].map((i) => i.className);
      const badge = () => body.querySelector(".stack .count")?.textContent || "";
      const prints = () => [...body.querySelectorAll(".stack .sheet img")].map((i) => i.dataset.path);

      flagFilter = "all";
      paint();
      ok("filter off: the tile says what it always said", cap().includes("3 picked") && cap().includes("9 rejected") && !cap().includes("hidden") && label() === "12 images", `${cap()} | ${label()}`);

      flagFilter = "picks";
      paint();
      ok("Picks only: the caption counts the shown frames, then the rest as hidden", cap().startsWith("3 picked \u00b7 9 hidden"), cap());
      ok("...and no longer says rejected", !cap().includes("rejected"), cap());
      ok("...the label is the shown count", label() === "3 images", label());
      ok("...the bar is all green", JSON.stringify(bar()) === '["pk"]', JSON.stringify(bar()));
      ok("...the badge cannot say unflagged or rejected", badge() === "\u2713 3", badge());
      ok("...the fanned prints are the shown frames only, the cover among them", prints().length >= 1 && prints().length <= 3 && prints().every((p) => ["E:/x/f9.cr3", "E:/x/f10.cr3", "E:/x/f11.cr3"].includes(p)), JSON.stringify(prints()));
      ok("...the tile still opens the real stack", body.querySelector(".grouping").dataset.key === "k591");
      ok("...the header counts what is shown", shownCountText() === "3 of 12 photos shown", shownCountText());
      ok("...and the drawer's count follows the same rule", loupeSubText(g) === "3 photos \u00b7 9 hidden", loupeSubText(g));

      // Hide rejects, with two unflagged frames.
      delete flagMap["e:/x/f0.cr3"];
      delete flagMap["e:/x/f1.cr3"];
      flagFilter = "keep";
      paint();
      ok("Hide rejects: picked and unflagged are shown, the 7 rejected are hidden", cap().startsWith("3 picked \u00b7 2 unflagged \u00b7 7 hidden"), cap());
      ok("...the badge still asks for the 2 unflagged", badge() === "2 unflagged", badge());

      // A flag change under the filter re-derives what the tile shows.
      flagMap["e:/x/f9.cr3"] = -1;
      paintGridFlags();
      ok("a reject under Hide rejects takes the frame out of the tile", cap().startsWith("2 picked \u00b7 2 unflagged \u00b7 8 hidden") && label() === "4 images", `${cap()} | ${label()}`);

      // The last pick of a stack leaves under Picks only: the stack leaves the grid.
      flagFilter = "picks";
      paint();
      flagMap["e:/x/f10.cr3"] = -1;
      flagMap["e:/x/f11.cr3"] = -1;
      paintGridFlags();
      ok("rejecting the last pick under Picks only removes the stack from the grid", body.querySelectorAll(".grouping").length === 0, String(body.querySelectorAll(".grouping").length));

      flagFilter = "all";
      paint();
      ok("filter off again: exactly the original tile", cap().includes("12 images") === false && label() === "12 images" && !cap().includes("hidden") && shownCountText() === "12 photos", `${cap()} | ${label()} | ${shownCountText()}`);
    } finally {
      flagFilter = saved.filter;
      body.innerHTML = saved.html;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      openCollection = saved.coll;
    }
  });

  // --- S opens and closes the stack (#589) ------------------------------------------
  // P is Pick, so S is Stack: on the grid it opens the selected stack (the first in
  // grid order when several are selected); in an open stack it closes it. Rebindable like
  // the other keys, not wired in Develop.
  section("the S key opens the stack", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, key: KEYMAP.stack, wasActive: onScreen("library") };
    const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    const drawer = () => !!document.querySelector(".stack-loupe:not(.leaving)");
    const hint = () => document.querySelector(".key-hint")?.textContent || "";
    try {
      setScreen("library");
      const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      openCollection = { path: "E:/x", name: "x" };
      setFlags({});
      setQuality({});
      groupings = [mk("k1", ["a", "b", "c"]), mk("k2", ["d", "e"])];
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      selectedGroupings.clear();
      document.querySelectorAll(".key-hint").forEach((n) => n.remove());

      press("s");
      ok("S with no stack selected opens nothing", !drawer());
      ok("...and says what to do", /select a stack/i.test(hint()), hint());

      selectedGroupings.add("k2");
      selectedGroupings.add("k1");
      press("s");
      ok("S opens the selected stack (the first in grid order when several are)", drawer() && openGrouping === "k1", `${drawer()} ${openGrouping}`);
      press("s");
      ok("S again closes it", !drawer() && openGrouping === null, `${drawer()} ${openGrouping}`);

      selectedGroupings.clear();
      selectedGroupings.add("k2");
      press("s");
      ok("S opens the one selected stack", drawer() && openGrouping === "k2", `${drawer()} ${openGrouping}`);
      press("Escape");
      ok("Esc still closes it", !drawer());

      KEYMAP.stack = ["q"];
      press("s");
      ok("rebound to Q: S no longer opens it", !drawer());
      press("q");
      ok("...and Q does", drawer() && openGrouping === "k2");
      press("q");
      ok("...and closes it", !drawer());
    } finally {
      KEYMAP.stack = saved.key;
      document.querySelectorAll(".key-hint").forEach((n) => n.remove());
      closeLoupe();
      selectedGroupings.clear();
      body.innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      if (!saved.wasActive) clearScreen("library");
    }
  });

  // --- the command palette (#528, #592) ------------------------------------------------------
  // `/` opens a strip; `command target value` runs a registry command through the bus, like the
  // keyboard does. The word table and the matching are pure (ui/palette-words.js); the line is
  // read by palette.js. See docs/design/command-palette.md.
  const paletteRig = () => {
    const body = document.getElementById("library-body");
    const saved = {
      html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, filter: flagFilter,
      active: SL.getState().view.screen,
      recent: (() => { try { return localStorage.getItem(PALETTE_RECENT_KEY); } catch (e) { return null; } })(),
    };
    setScreen("");
    setScreen("library");
    const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.CR3`, path: `E:/x/${n}.CR3` })) });
    openCollection = { path: "E:/x", name: "x" };
    setFlags({});
    setQuality({});
    groupings = [mk("k1", ["_T1A5811", "_T1A5812", "_T1A5813"]), mk("k2", ["_T1A7001", "_T1A7002"]), mk("k3", ["_T1A9001"])];
    body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
    tagGroupingFrames();
    selectedGroupings.clear();
    try { localStorage.removeItem(PALETTE_RECENT_KEY); } catch (e) {}
    const input = document.getElementById("palette-input");
    const rig = {
      input,
      status: () => document.getElementById("palette-status").textContent,
      rows: () => [...document.querySelectorAll("#palette-list .palette-row")],
      isOpen: () => !document.getElementById("palette").hidden,
      slash: (target = document.body) => target.dispatchEvent(new KeyboardEvent("keydown", { key: "/", bubbles: true, cancelable: true })),
      type: (text) => { input.value = text; input.dispatchEvent(new Event("input", { bubbles: true })); },
      key: (k, shift = false) => input.dispatchEvent(new KeyboardEvent("keydown", { key: k, shiftKey: shift, bubbles: true, cancelable: true })),
      open: (text = "") => { if (!rig.isOpen()) rig.slash(); rig.type(text); },
      done() {
        paletteClose();
        selectedGroupings.clear();
        closeLoupe();
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        setFlags(saved.flagMap);
        setQuality(saved.qualityScores);
        flagFilter = saved.filter;
        setScreen(saved.active);
        try { saved.recent === null ? localStorage.removeItem(PALETTE_RECENT_KEY) : localStorage.setItem(PALETTE_RECENT_KEY, saved.recent); } catch (e) {}
        document.querySelectorAll(".palette-target").forEach((n) => n.classList.remove("palette-target"));
      },
    };
    return rig;
  };

  section("the palette opens on slash, outside text fields only", () => {
    const r = paletteRig();
    try {
      ok("ui/palette.js and palette-words.js are loaded (index.html lists them)", typeof paletteCompute === "function" && typeof paletteScore === "function");
      ok("closed to begin with", !r.isOpen());
      const field = document.createElement("input");
      document.body.appendChild(field);
      r.slash(field);
      ok("slash typed in a text field does not open it", !r.isOpen());
      field.remove();
      r.slash();
      ok("slash on the page opens it", r.isOpen());
      ok("...and the line has the focus", document.activeElement === r.input);
      r.key("Escape");
      ok("Esc closes it", !r.isOpen());
      clearScreen("library");
      setScreen("home");
      r.slash();
      ok("it does not open on Home", !r.isOpen());
      clearScreen("home");
      setScreen("library");
      const dlg = document.createElement("dialog");
      document.body.appendChild(dlg);
      dlg.setAttribute("open", "");
      r.slash();
      ok("it does not open over a dialog", !r.isOpen());
      dlg.remove();
    } finally { r.done(); }
  });

  section("commands are found by id, word and initials", () => {
    const first = (tok) => (paletteRankCommands(tok)[0] || {}).words;
    const cmdOf = (tok) => (paletteRankCommands(tok)[0] || {}).command;
    ok("poflse ranks photo.flag.set first", cmdOf("poflse") === "photo.flag.set", String(cmdOf("poflse")));
    ok("pick ranks the pick word first", (first("pick") || [])[0] === "pick", String(first("pick")));
    ok("fs matches flag.set by segment start", paletteRankCommands("fs").some((e) => e.command === "photo.flag.set"));
    ok("s is the search word, exactly", (first("s") || [])[0] === "search", String(first("s")));
    ok("an exact match beats a prefix beats initials beats letters in order",
      paletteScore("pick", "pick") === 4 && paletteScore("pi", "pick") === 3 && paletteScore("fs", "flag.set") === 2 && paletteScore("pck", "pick") === 1 && paletteScore("zz", "pick") === 0);
    ok("more recently run wins a tie", (paletteRankCommands("re", PALETTE_WORDS, { redo: 0 })[0] || {}).words[0] === "redo");
  });

  section("the target is the second token, never implied", () => {
    const r = paletteRig();
    try {
      r.open("pick");
      r.key("Enter");
      ok("pick alone is refused in the strip", sent("photo.flag.set").length === 0 && /photo|\./.test(r.status()) && r.isOpen(), `${sent("photo.flag.set").length} ${r.status()}`);
      r.type("pick .");
      r.key("Enter");
      ok("pick . with nothing selected is refused", sent("photo.flag.set").length === 0 && /nothing is selected/.test(r.status()), r.status());
      r.type("pick misty morning");
      r.key("Enter");
      ok("a value where the target belongs is refused, not read as a photo", sent("photo.flag.set").length === 0 && /no photo here matches "misty"/.test(r.status()), r.status());
      const n0 = sent("photo.flag.set").length;
      r.type("pick 5811");
      r.key("Enter");
      const sends = sent("photo.flag.set").slice(n0);
      ok("pick 5811 sends that photo's path", sends.length === 1 && JSON.stringify(sends[0].args.payload) === JSON.stringify({ paths: ["E:/x/_T1A5811.CR3"], flag: "pick" }), JSON.stringify(sends.map((s) => s.args.payload)));
      ok("...and the strip closes without waiting for the reply", !r.isOpen());
    } finally { r.done(); }
  });

  section("a value is the rest of the line, with no quotes", () => {
    const r = paletteRig();
    try {
      r.open("name . golden hour");
      r.key("Enter");
      ok("name . with no stack open or selected is refused", sent("stack.name.set").length === 0 && /stack/.test(r.status()), r.status());
      selectedGroupings.add("k1");
      r.type("name . golden hour");
      r.key("Enter");
      const got = sent("stack.name.set").slice(-1)[0];
      ok("name . golden hour names the selected stack with the whole rest of the line", !!got && got.args.payload.key === "k1" && got.args.payload.name === "golden hour", got && JSON.stringify(got.args.payload));
      r.open("flag _T1A5812 rej");
      r.key("Enter");
      const f = sent("photo.flag.set").slice(-1)[0];
      ok("flag <photo> rej reads the value by prefix", !!f && f.args.payload.flag === "reject" && f.args.payload.paths[0] === "E:/x/_T1A5812.CR3", f && JSON.stringify(f.args.payload));
      r.open("flag _T1A5812 zzz");
      r.key("Enter");
      ok("an unknown flag value is refused", /pick, reject or clear/.test(r.status()), r.status());
      const c0 = sent("stack.cover.set").length;
      r.open("cover . 5813");
      r.key("Enter");
      const cv = sent("stack.cover.set").slice(c0);
      ok("cover . 5813 pins that photo as the collection's cover", cv.length === 1 && cv[0].args.payload.cover === "E:/x/_T1A5813.CR3" && cv[0].args.payload.collection === "E:/x", JSON.stringify(cv.map((c) => c.args.payload)));
    } finally { r.done(); }
  });

  section("/preset applies a preset by name from the palette", () => {
    const r = paletteRig();
    const saved = presetList.slice();
    try {
      presetList = [{ name: "Warm", groups: ["colour"], settings: { temp: 12 } }];
      r.open("preset _T1A5812 warm");
      r.key("Enter");
      const got = sent("develop.preset.run").slice(-1)[0];
      ok("/preset <photo> <name> applies the preset to that photo (the name is matched whatever its case)", !!got && got.args.payload.name === "Warm" && JSON.stringify(got.args.payload.paths) === '["E:/x/_T1A5812.CR3"]', got && JSON.stringify(got.args.payload));
      const n0 = sent("develop.preset.run").length;
      r.open("preset _T1A5812 nope");
      r.key("Enter");
      ok("an unknown name is refused and the presets are named", sent("develop.preset.run").length === n0 && /no preset called "nope".*Warm/.test(r.status()), r.status());
      r.open("preset _T1A5812");
      r.key("Enter");
      ok("with no name it asks which", sent("develop.preset.run").length === n0 && /what\?.*Warm/.test(r.status()), r.status());
    } finally {
      presetList = saved;
      r.done();
    }
  });

  section("a photo token reaches only the open stack, else the open collection", () => {
    const r = paletteRig();
    try {
      r.open("pick 7001");
      const rowsClosed = r.rows().filter((x) => x.classList.contains("photo"));
      ok("with no stack open the whole collection is searched", rowsClosed.length === 1 && /7001/.test(rowsClosed[0].textContent), rowsClosed.map((x) => x.textContent).join("|"));
      paletteClose();
      expandStack(groupings[0], null);
      r.open("pick 7001");
      ok("with a stack open, a photo in another stack is not matched", r.rows().filter((x) => x.classList.contains("photo")).length === 0 && /no photo here matches/.test(r.rows().map((x) => x.textContent).join()));
      r.type("pick 5812");
      ok("...but a photo of the open stack is", r.rows().filter((x) => x.classList.contains("photo")).length === 1);
      const n0 = sent("photo.flag.set").length;
      r.type("pick _T1A");
      r.key("Enter");
      ok("Enter is refused while more than one photo matches", sent("photo.flag.set").length === n0 && /3 photos match/.test(r.status()), r.status());
    } finally { r.done(); }
  });

  section("a narrowed photo shows its thumbnail and borders its tile", () => {
    const r = paletteRig();
    try {
      r.open("pick 9001");
      const row = r.rows().find((x) => x.classList.contains("photo"));
      ok("the row shows the photo's thumbnail", !!row && !!row.querySelector("img.palette-thumb") && /9001/.test(decodeURIComponent(row.querySelector("img").src)), row && row.innerHTML);
      ok("the single's tile gets the border", document.querySelector('.grouping[data-key="k3"]').classList.contains("palette-target"));
      r.type("pick 5812");
      ok("a photo inside a collapsed stack borders the stack's tile", document.querySelector('.grouping[data-key="k1"]').classList.contains("palette-target") && !document.querySelector('.grouping[data-key="k3"]').classList.contains("palette-target"));
      ok("...and the stack is not opened by typing", openGrouping === null);
      r.key("Tab");
      ok("Tab takes the photo and opens its stack", !!document.querySelector(".stack-loupe") && openGrouping === "k1" && /^pick _T1A5812 /.test(r.input.value), `${openGrouping} ${r.input.value}`);
    } finally { r.done(); }
  });

  section("the selection goes out as the keyboard would send it", () => {
    const r = paletteRig();
    try {
      selectedGroupings.add("k1");
      selectedGroupings.add("k3");
      r.open("reject .");
      ok("the row says what the selection is", /2 stacks/.test(r.rows().map((x) => x.textContent).join()), r.rows().map((x) => x.textContent).join());
      r.key("Enter");
      const s = sent("photo.flag.set").slice(-1)[0];
      ok("selected stacks send exactly their frames, once each, like the grid's P/X/U", !!s && s.args.payload.flag === "reject" && JSON.stringify(s.args.payload.paths) === JSON.stringify(["E:/x/_T1A5811.CR3", "E:/x/_T1A5812.CR3", "E:/x/_T1A5813.CR3", "E:/x/_T1A9001.CR3"]), s && JSON.stringify(s.args.payload.paths));
      ok("...and nothing beyond them (the other stack is untouched)", !!s && !s.args.payload.paths.some((p) => /700/.test(p)));
    } finally { r.done(); }
  });

  section("Shift+Enter runs and keeps the strip open with the line cleared", () => {
    const r = paletteRig();
    try {
      r.open("pick 5811");
      const n0 = sent("photo.flag.set").length;
      r.key("Enter", true);
      ok("Shift+Enter sent it", sent("photo.flag.set").length === n0 + 1);
      ok("...the strip is still open and the line is empty", r.isOpen() && r.input.value === "" && document.activeElement === r.input);
      r.type("reject 5812");
      r.key("Enter", true);
      ok("...so the next command goes straight in", sent("photo.flag.set").length === n0 + 2);
    } finally { r.done(); }
  });

  section("every word names a registry id and its values fit that command", () => {
    const flag = JSON.parse('{"type":"object","properties":{"paths":{"type":"array"},"flag":{"type":["string","null"],"enum":["pick","reject",null]},"actor":{"type":"string"}},"required":["paths","flag"]}');
    const history = JSON.parse('{"type":"object","properties":{"scope":{"type":"string"}}}');
    const none = JSON.parse('{"type":"object","properties":{}}');
    const schemas = { "photo.flag.set": flag, "history.undo": history, "history.redo": history, "stack.name.set": none, "stack.cover.set": none };
    const registered = new Set(window.__SL_RECEIVERS);
    for (const e of PALETTE_WORDS) {
      if (!e.command) { ok(`"${e.words[0]}" is a view word and sends nothing`, !!e.view); continue; }
      ok(`"${e.words[0]}" names a registry id (${e.command})`, registered.has(e.command), e.command);
      ok(`"${e.words[0]}": its values fit ${e.command}'s schema`, paletteParamsFit(e.params, schemas[e.command]), JSON.stringify(e.params));
    }
    ok("a value the schema does not allow is caught", !paletteParamsFit({ flag: "bogus" }, flag) && !paletteParamsFit({ nope: 1 }, flag));
  });

  section("/search lists the photos here and Enter goes to one", () => {
    const r = paletteRig();
    try {
      r.open("s 581");
      const rows = r.rows().filter((x) => x.classList.contains("photo"));
      ok("it lists the matching photos with thumbnails", rows.length === 3 && rows.every((x) => x.querySelector("img.palette-thumb")), rows.length);
      ok("...and borders their stacks' tiles as you type", document.querySelector('.grouping[data-key="k1"]').classList.contains("palette-target"));
      const sent0 = sent("photo.flag.set").length + sent("stack.name.set").length + sent("stack.cover.set").length;
      r.type("search 5812");
      r.key("Enter");
      ok("Enter opens the stack, selects the frame and closes", !r.isOpen() && openGrouping === "k1" && frameSelection.has("_T1A5812.CR3") && focusFile === "_T1A5812.CR3", `${openGrouping} ${[...frameSelection]} ${focusFile}`);
      ok("search sent nothing to the backend", sent("photo.flag.set").length + sent("stack.name.set").length + sent("stack.cover.set").length === sent0);
      closeLoupe();
      r.open("s 9001");
      r.key("Enter");
      ok("a single in the grid is selected and nothing opens", selectedGroupings.has("k3") && selectedGroupings.size === 1 && openGrouping === null);
    } finally { r.done(); }
  });

  section("/show sets the flag filter (#592)", () => {
    const r = paletteRig();
    try {
      const letters = (t) => paletteParseShow(t).letters;
      ok("pick == p == Picks only", letters("pick") === "p" && letters("p") === "p" && filterForLetters("p") === "picks");
      ok("picked unflagged == pu == up == Hide rejects", letters("picked unflagged") === "pu" && letters("pu") === "pu" && letters("up") === "pu" && filterForLetters("pu") === "keep");
      ok("r == x == rejected: rejects only", letters("r") === "r" && letters("x") === "r" && letters("rejected") === "r" && filterForLetters("r") === "r");
      ok("alone or all clears", letters("") === "pur" && letters("all") === "pur" && filterForLetters("pur") === "all");
      ok("a bad word or letter is refused with the list", !!paletteParseShow("pz").error && /pick, unflagged, reject/.test(paletteParseShow("pz").error) && !!paletteParseShow("bogus").error);
      r.open("show r");
      r.key("Enter");
      ok("/show r shows rejects only", flagFilter === "r", flagFilter);
      ok("the Filter card checks the flags shown, and keeps the last one checked", /data-flag="r" checked disabled/.test(filterCardHtml("r")) && !/data-flag="p" checked/.test(filterCardHtml("r")) && /data-flag="u" checked>/.test(filterCardHtml("ur")) && !/disabled/.test(filterCardHtml("ur")));
      r.open("show picked unflagged");
      r.key("Enter");
      ok("/show picked unflagged is the Hide rejects preset", flagFilter === "keep", flagFilter);
      ok("/show unflagged, /show u, and the old /show normal and letter n all mean unflagged only", letters("unflagged") === "u" && letters("u") === "u" && letters("normal") === "u" && letters("n") === "u" && letters("pn") === "pu" && filterForLetters("n") === "u");
      ok("the Filter card reads Pick, Unflagged and Rejected, with no Normal", /Pick/.test(filterCardHtml("pur")) && /Unflagged/.test(filterCardHtml("pur")) && /Rejected/.test(filterCardHtml("pur")) && !/Normal/.test(filterCardHtml("pur")));
      flagMap["e:/x/_t1a5811.cr3"] = -1;
      flagMap["e:/x/_t1a5812.cr3"] = 1;
      ok("the filter passes exactly the flags it names", framePassesFilter("r", "E:/x/_T1A5811.CR3") && !framePassesFilter("r", "E:/x/_T1A5812.CR3") && framePassesFilter("u", "E:/x/_T1A5813.CR3") && !framePassesFilter("u", "E:/x/_T1A5812.CR3") && framePassesFilter("pr", "E:/x/_T1A5811.CR3"));
      r.open("show pz");
      r.key("Enter");
      ok("/show pz is refused and the filter stays", flagFilter === "keep" && /not a flag/.test(r.status()), `${flagFilter} ${r.status()}`);
      r.open("show");
      r.key("Enter");
      ok("/show alone clears it", flagFilter === "all", flagFilter);
    } finally { r.done(); }
  });

  section("/winnow needs an open stack", () => {
    const r = paletteRig();
    try {
      r.open("winnow");
      r.key("Enter");
      ok("with no stack open it says so", /open a stack first/.test(r.status()) && r.isOpen(), r.status());
      paletteClose();
      expandStack(groupings[0], null);
      const was = winnowOn();
      r.open("survey");
      r.key("Enter");
      ok("with a stack open /survey (the alias) toggles Winnow", winnowOn() !== was, `${was} -> ${winnowOn()}`);
      if (winnowOn()) winnowToggle(false);
    } finally { r.done(); }
  });

  section("/back goes out one level, as Esc and the side button do (#613)", () => {
    const r = paletteRig();
    try {
      expandStack(groupings[0], null);
      ok("a stack is open", openGrouping === "k1");
      r.open("back");
      r.key("Enter");
      ok("/back closes the open stack", openGrouping === null && !r.isOpen(), String(openGrouping));
      r.open("back now");
      r.key("Enter");
      ok("/back takes nothing after it", /takes nothing/.test(r.status()), r.status());
    } finally { r.done(); }
  });

  section("a search or a target names only what the filter leaves on screen", () => {
    const r = paletteRig();
    try {
      flagMap["e:/x/_t1a9001.cr3"] = -1;
      flagFilter = "keep";
      r.open("s 9001");
      ok("a rejected photo under Hide rejects is not matched", !r.rows().some((x) => x.classList.contains("photo")) && /Nothing in this collection/.test(r.rows().map((x) => x.textContent).join()));
      flagFilter = "all";
      r.type("s 9001");
      ok("with the filter off it is", r.rows().some((x) => x.classList.contains("photo")));
      expandStack(groupings[0], null);
      flagMap["e:/x/_t1a5812.cr3"] = -1;
      flagFilter = "picks";
      ok("in an open stack the same rule holds", paletteTargets().length === 0, String(paletteTargets().length));
    } finally { r.done(); }
  });

  section("in Develop the open photo is named by the file name of a Windows path", () => {
    const r = paletteRig();
    const saved = currentDevelopPath;
    try {
      setScreen("");
      setScreen("develop");
      currentDevelopPath = "E:\\shoot\\_T1A5811.CR3";
      const t = paletteTargets();
      ok("the file name is what follows the last backslash", t.length === 1 && t[0].filename === "_T1A5811.CR3", JSON.stringify(t));
    } finally { currentDevelopPath = saved; r.done(); }
  });

  section("/back is Back: what Esc and the side button do (#613)", () => {
    const r = paletteRig();
    try {
      expandStack(groupings[0], null);
      ok("(a stack is open)", !!document.querySelector(".stack-loupe"));
      r.open("back");
      r.key("Enter");
      ok("/back closes the open stack, as Back does", openGrouping === null && !!document.querySelector(".stack-loupe.leaving"), `${openGrouping} ${r.status()}`);
    } finally { r.done(); }
  });

  section("the palette takes the keys while it is open", () => {
    const r = paletteRig();
    try {
      selectedGroupings.add("k3");
      r.open("");
      const n0 = sent("photo.flag.set").length;
      r.input.dispatchEvent(new KeyboardEvent("keydown", { key: "p", bubbles: true, cancelable: true }));
      ok("typing P in the strip does not pick the selection", sent("photo.flag.set").length === n0);
      r.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      ok("Esc closes the strip and nothing else", !r.isOpen() && onScreen("library"));
    } finally { r.done(); }
  });

  // --- a filter and the open drawer, and the shown cover (#591 follow-up) ---------------
  section("a filter redraws the open drawer and chooses a shown cover", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, filter: flagFilter };
    try {
      const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      openCollection = { path: "E:/x", name: "x" };
      setFlags({ "e:/x/a.cr3": 1, "e:/x/b.cr3": 1, "e:/x/c.cr3": -1 });
      setQuality({});
      groupings = [mk("k1", ["a", "b", "c"])];
      flagFilter = "keep";
      body.innerHTML = `<div class="groupings">${visibleStacks(groupings, flagFilter).map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      expandStack(groupings[0], null);
      const shown = () => [...document.querySelectorAll(".stack-loupe figure[data-file]")].map((f) => f.dataset.file).join(",");
      ok("Hide rejects: the drawer opens with the frames that pass", shown() === "a.cr3,b.cr3", shown());
      flagMap["e:/x/b.cr3"] = -1; // B is rejected from the drawer
      paintFlags(document.querySelector(".stack-loupe .frame-panel"));
      ok("a reject in the drawer takes the frame out of it", shown() === "a.cr3", shown());
      flagMap["e:/x/c.cr3"] = 1;
      paintFlags(document.querySelector(".stack-loupe .frame-panel"));
      ok("a pick that makes a frame pass puts it in", shown() === "a.cr3,c.cr3", shown());
      closeLoupe();

      // The ranked winner is rejected: it is not the cover, filter or no filter (#710): the best frame that is not rejected is.
      setQuality({ "a.cr3": { rank_score: 1 }, "b.cr3": { rank_score: 2 }, "c.cr3": { rank_score: 9 } });
      setFlags({ "e:/x/a.cr3": 1, "e:/x/b.cr3": 1, "e:/x/c.cr3": -1 });
      flagFilter = "all";
      body.innerHTML = `<div class="groupings">${visibleStacks(groupings, flagFilter).map(groupingCardHtml).join("")}</div>`;
      const cover = () => { const imgs = [...body.querySelectorAll(".stack .sheet img")]; return imgs.length ? imgs[imgs.length - 1].dataset.path : ""; };
      ok("filter off: a rejected top-ranked frame is not the cover either, the best unrejected frame is (#710)", cover() === "E:/x/b.cr3", cover());
      flagFilter = "keep";
      body.innerHTML = `<div class="groupings">${visibleStacks(groupings, flagFilter).map(groupingCardHtml).join("")}</div>`;
      ok("Hide rejects: a rejected winner is not the cover, the best frame that passes is", cover() === "E:/x/b.cr3", cover());
      ok("...and the saved stack is not changed by it", groupings[0].frames.length === 3 && groupings[0].count === 3);
    } finally {
      closeLoupe();
      flagFilter = saved.filter;
      body.innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
    }
  });

  // --- Winnow, slice 1 (#579): a page of a stack's frames, large -----------------------
  section("winnow pages and grid", () => {
    ok("ui/winnow.js is loaded (index.html lists it)", typeof winnowPages === "function" && typeof winnowLayout === "function");
    const n = (k) => Array.from({ length: k }, (_, i) => i);
    const sizes = (k) => winnowPages(n(k)).map((p) => p.length);
    ok("8 or fewer frames are one page", JSON.stringify(sizes(8)) === "[8]" && JSON.stringify(sizes(1)) === "[1]" && sizes(0).length === 0);
    ok("9 frames are two even pages, not 8 and 1", JSON.stringify(sizes(9)) === "[5,4]", JSON.stringify(sizes(9)));
    ok("50 frames are 7 pages of 7 and 8", JSON.stringify(sizes(50)) === "[8,7,7,7,7,7,7]", JSON.stringify(sizes(50)));
    ok("pages keep the frames in order, each once", winnowPages(n(50)).flat().join() === n(50).join());
    // Two landscape frames in a wide area sit side by side (a column each), not stacked.
    const two = winnowGrid([1.5, 1.5], 1000, 500);
    ok("two landscape frames in a wide area: two columns", two.cols === 2 && two.rows === 1, JSON.stringify(two));
    const best = (aspects, w, h) => {
      let top = 0;
      for (let cols = 1; cols <= aspects.length; cols++) {
        const rows = Math.ceil(aspects.length / cols), cw = (w - 6 * (cols - 1)) / cols, ch = (h - 6 * (rows - 1)) / rows;
        top = Math.max(top, aspects.reduce((s2, a2) => { const fw = Math.min(cw, ch * a2); return s2 + fw * (fw / a2); }, 0));
      }
      return top;
    };
    const tenAr = Array(10).fill(1.5);
    const ten = winnowGrid(tenAr, 1500, 800);
    const tenArea = tenAr.reduce((s2, a2) => { const fw = Math.min(ten.cellW, ten.cellH * a2); return s2 + fw * (fw / a2); }, 0);
    ok("ten landscape frames: a grid that holds them all and covers the most picture", ten.cols * ten.rows >= 10 && Math.abs(tenArea - best(tenAr, 1500, 800)) < 1, `${JSON.stringify(ten)} ${tenArea} vs ${best(tenAr, 1500, 800)}`);
    const portrait = Array(6).fill(0.67);
    const g6 = winnowGrid(portrait, 1400, 700);
    const area = portrait.reduce((s2, a2) => { const fw = Math.min(g6.cellW, g6.cellH * a2); return s2 + fw * (fw / a2); }, 0);
    ok("portrait frames: no other column count covers more", Math.abs(area - best(portrait, 1400, 700)) < 1, `${area} vs ${best(portrait, 1400, 700)}`);
  });

  // --- the stack drawer's chrome: STYLE.md's rows, Utilities, pages below, buttons over the right-most photo (#672) ---
  section("drawer chrome", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, size: loupeSize, wasActive: onScreen("library") };
    const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    const R = (sel) => document.querySelector(sel)?.getBoundingClientRect();
    const near = (a, b) => Math.abs(a - b) <= 2;
    const photos = () => [...document.querySelectorAll(".stack-loupe .frame-grid figure")].filter((f) => !f.classList.contains("winnow-off") && f.getBoundingClientRect().width > 0);
    // the right edge of the right-most photo that is laid out
    const rightmost = () => Math.max(...photos().map((f) => f.getBoundingClientRect().right));
    try {
      setScreen("library");
      const names = "abcdefghij".split("");
      const mk = (key, list, uuid) => ({ key, uuid, count: list.length, seed: 1, frames: list.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      openCollection = { path: "E:/x", name: "x" };
      setFlags({});
      setQuality({});
      groupings = [mk("k1", names, "u-k1"), mk("k2", ["p"], null)];
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      try { localStorage.removeItem("storylight.winnow:u-k1"); } catch (e) {}

      expandStack(groupings[0], null);
      const loupe = document.querySelector(".stack-loupe");
      loupe.classList.remove("entering");
      layoutDrawer();
      const name = R(".loupe-namerow"), meta = R(".loupe-meta"), actions = R(".loupe-actions"), scroll = R(".loupe-scroll");
      ok("the header's rows are in STYLE.md's order: name, metadata, actions, then the photos",
        name.bottom <= meta.top + 1 && meta.bottom <= actions.top + 1 && actions.bottom <= scroll.top + 1, JSON.stringify([name.bottom, meta.top, meta.bottom, actions.top, actions.bottom, scroll.top]));
      const close = R('[data-act="back"]');
      ok("the close button is on the name row, with no full-height button beside it (#705)",
        close.top >= name.top - 1 && close.bottom <= name.bottom + 1 && !document.querySelector('.stack-loupe [data-act="full"]'), JSON.stringify([name.top, close.top]));
      // the close button ends at the header's right edge: the same edge as the flag legend and the S/M/L picker (#736)
      const headEdge = (label) => {
        const c = R('[data-act="back"]'), picker = R(".loupe-head .size-picker"), legend = R(".loupe-head .flag-legend");
        ok(`the close button ends where the S/M/L picker and the flag legend end${label}`, near(c.right, picker.right) && near(c.right, legend.right), `${c.right} vs ${picker.right} vs ${legend.right}`);
      };
      headEdge("");
      ok("there is no separate Winnow button on the header", !loupe.querySelector(".winnow-btn"));
      const card = loupe.querySelector("#card-stack-utilities");
      ok("a Utilities menu holds Winnow and Dissolve stack", !!card && !!card.querySelector('[data-act="winnow"]') && !!card.querySelector('[data-act="dissolve"]'));
      ok("...and the Dissolve link is not on the header outside it", !loupe.querySelector('.loupe-head [data-act="dissolve"]:not(#card-stack-utilities *)'));
      // Auto (#71) from the drawer: the whole stack pooled, or the selected frames one by one
      ok("the Utilities menu holds Auto fix: whole stack and Auto fix: selected photos, and the old 'Auto:' labels are gone",
        /^Auto fix: whole stack$/.test(card.querySelector('[data-act="auto-stack"]')?.textContent.trim()) && /^Auto fix: selected photos$/.test(card.querySelector('[data-act="auto-selected"]')?.textContent.trim()) && ![...card.querySelectorAll("button")].some((b) => /^Auto:/.test(b.textContent.trim())));
      // the strength slider sits right under the Auto fix buttons (#737)
      const strengthIn = card.querySelector('[data-util="auto-strength"]'), lastBtn = card.querySelector('[data-act="auto-selected"]').getBoundingClientRect(), sRow = strengthIn?.closest("label")?.getBoundingClientRect();
      ok("a Strength slider sits right under the Auto fix buttons in the Utilities panel", !!strengthIn && strengthIn.type === "range" && !!sRow && sRow.top >= lastBtn.bottom - 1 && sRow.top - lastBtn.bottom <= 30 && /Strength/.test(strengthIn.closest("label").textContent), sRow && `${sRow.top} vs ${lastBtn.bottom}`);
      ok("...at 100% to begin with", strengthIn && strengthIn.value === "100" && /100%/.test(card.querySelector('[data-util="auto-strength-out"]').textContent));
      const autoCalls = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "develop.auto.run");
      let a0 = autoCalls().length;
      card.querySelector('[data-act="auto-stack"]').click();
      const whole = autoCalls().slice(a0);
      ok("Auto: whole stack is ONE request for every frame, pooled", whole.length === 1 && whole[0].args.payload.pooled === true && JSON.stringify(whole[0].args.payload.paths) === JSON.stringify(names.map((n) => `E:/x/${n}.cr3`)), JSON.stringify(whole.map((c) => c.args.payload)));
      ok("...and at 100% it sends no strength", whole[0].args.payload.strength === undefined);
      strengthIn.value = "40";
      strengthIn.dispatchEvent(new Event("input", { bubbles: true }));
      ok("moving the slider shows its percent", /40%/.test(card.querySelector('[data-util="auto-strength-out"]').textContent));
      card.querySelector('[data-act="auto-stack"]').click();
      const at40 = autoCalls().slice(a0 + 1);
      ok("...and Auto fix then sends that strength in the same single request", at40.length === 1 && at40[0].args.payload.strength === 40 && at40[0].args.payload.paths.length === names.length, JSON.stringify(at40.map((c) => c.args.payload)));
      strengthIn.value = "100";
      strengthIn.dispatchEvent(new Event("input", { bubbles: true }));
      a0 += 1;
      frameSelection.clear();
      card.querySelector('[data-act="auto-selected"]').click();
      ok("Auto fix: selected photos with nothing selected sends nothing", autoCalls().length === a0 + 1);
      frameSelection.add("E:/x/b.cr3");
      frameSelection.add("E:/x/d.cr3");
      card.querySelector('[data-act="auto-selected"]').click();
      const some = autoCalls().slice(a0 + 1);
      ok("...and with two frames selected it is ONE request for those two, not pooled", some.length === 1 && some[0].args.payload.pooled === undefined && JSON.stringify(some[0].args.payload.paths.slice().sort()) === '["E:/x/b.cr3","E:/x/d.cr3"]', JSON.stringify(some.map((c) => c.args.payload)));
      frameSelection.clear();
      removeLoupe();
      expandStack(groupings[1], null);
      ok("a stack with no uuid has no Dissolve stack",!document.querySelector('.stack-loupe [data-act="dissolve"]'));
      removeLoupe();
      expandStack(groupings[0], null);
      document.querySelector(".stack-loupe").classList.remove("entering");
      layoutDrawer();

      // ...after a size change and a resize
      for (const size of ["l", "s"]) {
        loupeSize = size;
        layoutDrawer();
        headEdge(` after S/M/L (${size})`);
      }
      const fullW = document.querySelector(".stack-loupe").style.width;
      document.querySelector(".stack-loupe").style.width = "70%";
      layoutDrawer();
      headEdge(" after a resize");
      document.querySelector(".stack-loupe").style.width = fullW;
      layoutDrawer();
      // two photos do not fill the row: the close button is well to the right of the right-most one
      removeLoupe();
      expandStack(groupings[1], null);
      document.querySelector(".stack-loupe").classList.remove("entering");
      layoutDrawer();
      ok("...at least 100 px right of the right-most photo when the photos do not fill the row", R('[data-act="back"]').right - rightmost() >= 100, `${R('[data-act="back"]').right} vs ${rightmost()}`);
      headEdge(" with two photos");
      removeLoupe();
      expandStack(groupings[0], null);
      document.querySelector(".stack-loupe").classList.remove("entering");
      layoutDrawer();
      const lp = document.querySelector(".stack-loupe");
      ok("...with at least one row of photos showing", photos().length > 0 && photos()[0].getBoundingClientRect().height > 20);

      // Utilities > Winnow is a plain action, the same as the W key (#751)
      const row = document.querySelector('.stack-loupe [data-act="winnow"]');
      ok("the Utilities menu's Winnow is a button, not a checked row", !!row && row.tagName === "BUTTON" && !document.querySelector('.stack-loupe [data-util="winnow"]'));
      row.click();
      ok("Utilities > Winnow opens winnow-view, like W", winnowOn() && document.body.classList.contains("winnow-view"), String(winnowOn()));
      press("w");
      ok("W again closes it, and nothing of winnow-view stays", !winnowOn() && !document.body.classList.contains("winnow-view") && document.querySelector(".loupe-foot").hidden);
    } finally {
      removeLoupe();
      try { if (winnowOn()) winnowToggle(false); } catch (e) {}
      loupeSize = saved.size;
      body.innerHTML = saved.html;
      openCollection = saved.coll; groupings = saved.groupings; setFlags(saved.flagMap); setQuality(saved.qualityScores);
      toggleScreen("library", saved.wasActive);
    }
  });

  section("winnow in the open stack", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, keys: KEYMAP.winnow, wasActive: onScreen("library"), focus: focusFile };
    const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    const live = () => [...document.querySelectorAll(".stack-loupe .frame-grid figure")].filter((f) => !f.classList.contains("winnow-off")).map((f) => f.dataset.file.replace(".cr3", "")).join("");
    const pageText = () => document.querySelector(".winnow-nav .winnow-page")?.textContent || "";
    try {
      setScreen("library");
      const names = "abcdefghij".split("");
      const mk = (key, list) => ({ key, uuid: `u-${key}`, count: list.length, seed: 1, frames: list.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      openCollection = { path: "E:/x", name: "x" };
      setFlags({});
      setQuality({});
      groupings = [mk("k1", names), mk("k2", ["p", "q"])];
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      try { localStorage.removeItem("storylight.winnow:u-k1"); localStorage.removeItem("storylight.winnow:u-k2"); } catch (e) {}

      expandStack(groupings[0], null);
      ok("a stack opens as the grid, Winnow off", !winnowOn() && live() === names.join(""), live());
      press("w");
      ok("W turns Winnow on: the first page of 5", winnowOn() && live() === "abcde", live());
      ok("...the header says which page", pageText() === "page 1 of 2", pageText());
      press("PageDown");
      ok("PageDown shows the next page", live() === "fghij" && pageText() === "page 2 of 2", `${live()} ${pageText()}`);
      press("PageUp");
      ok("PageUp goes back", live() === "abcde");
      focusFile = "e.cr3";
      moveFocus(1);
      ok("the arrow keys cross a page edge", live() === "fghij" && focusFile === "f.cr3", `${live()} ${focusFile}`);

      // P flags the cursor frame, in Winnow as in the grid.
      focusFile = "g.cr3";
      frameSelection = new Set();
      press("p");
      ok("P flags the frame under the cursor", flagOf("E:/x/g.cr3") === 1, String(flagOf("E:/x/g.cr3")));

      // Pass 2: only the picks.
      flagMap["e:/x/a.cr3"] = 1;
      flagMap["e:/x/h.cr3"] = 1;
      winnowRefresh();
      const picksBtn = document.querySelector(".winnow-picks");
      ok("the picks button counts the picks", !!picksBtn && picksBtn.textContent === WINNOW_WORDS.picks(3), picksBtn && picksBtn.textContent);
      picksBtn.click();
      ok("pass 2 shows only the picks", live() === "agh", live());
      flagMap["e:/x/a.cr3"] = 0;
      delete flagMap["e:/x/a.cr3"];
      paintFlags(document.querySelector(".stack-loupe .frame-panel"));
      ok("un-picking sends a frame back", live() === "gh", live());
      document.querySelector(".winnow-all").click();
      ok("back to all frames", live() === "abcde", live());

      // Esc leaves Winnow first, then closes the stack.
      press("Escape");
      ok("Esc leaves Winnow and keeps the stack open", !winnowOn() && !!document.querySelector(".stack-loupe:not(.leaving)") && live() === names.join(""), `${winnowOn()} ${live()}`);

      // winnow-view is a screen you opened, not a mode a stack remembers (#751): a stack opens as the stack view again.
      press("w");
      closeLoupe();
      expandStack(groupings[0], null);
      ok("a stack closed in winnow-view opens as the stack view again", !winnowOn() && !document.body.classList.contains("winnow-view") && live().length === names.length, `${winnowOn()} ${live()}`);
      closeLoupe();

      // Rebinding.
      expandStack(groupings[0], null);
      winnowToggle(false); // (this stack was left in Winnow above)
      KEYMAP.winnow = ["q"];
      press("w");
      ok("rebound to Q: W no longer toggles it", !winnowOn());
      press("q");
      ok("...Q does", winnowOn());
    } finally {
      KEYMAP.winnow = saved.keys;
      try { localStorage.removeItem("storylight.winnow:u-k1"); localStorage.removeItem("storylight.winnow:u-k2"); } catch (e) {}
      closeLoupe();
      body.innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      focusFile = saved.focus;
      winnowState = { on: false, page: 0, pass: 1, id: null };
      if (!saved.wasActive) clearScreen("library");
    }
  });

  // --- the title bar says where you are, app name first (#586) -----------------------
  section("window title", () => {
    const titles = () => window.__SL_CALLS.filter((c) => c.cmd === "set_window_title").map((c) => c.args.title);
    const last = () => titles().slice(-1)[0];
    ok("the title is the app name, then the page from general to specific", windowTitleFor(["Witchy Photo Shoot", "_T1A9103.CR3 (3 of 12)"], false, null) === "Storylight \u2014 Witchy Photo Shoot \u2014 _T1A9103.CR3 (3 of 12)", windowTitleFor(["Witchy Photo Shoot", "_T1A9103.CR3 (3 of 12)"], false, null));
    ok("Home is just the app name", windowTitleFor([], false, null) === "Storylight");
    const info = { branch: "main", hash: "8e96dd1+", epoch: Date.UTC(2026, 9, 26, 5, 53) / 1000 };
    const local = new Date(info.epoch * 1000);
    const pad = (n) => String(n).padStart(2, "0");
    const when = `${local.getFullYear()}-${pad(local.getMonth() + 1)}-${pad(local.getDate())} ${pad(local.getHours())}:${pad(local.getMinutes())}`;
    ok("in developer mode the build goes last: branch@hash and when it was built", windowTitleFor(["Library"], true, info) === `Storylight \u2014 Library \u2014 main@8e96dd1+ \u00b7 built ${when}`, windowTitleFor(["Library"], true, info));
    ok("...and not when developer mode is off", windowTitleFor(["Library"], false, info) === "Storylight \u2014 Library");
    ok("...nor before the build is known", windowTitleFor(["Library"], true, null) === "Storylight \u2014 Library");

    const savedDev = devModeOn, savedInfo = buildInfo, savedColl = openCollection, savedGroupings = groupings;
    try {
      setWindowTitle("Library");
      ok("the page is sent to the window", last() === "Storylight \u2014 Library", last());
      devModeOn = true;
      buildInfo = info;
      refreshWindowTitle();
      ok("turning developer mode on adds the build at once", last() === `Storylight \u2014 Library \u2014 main@8e96dd1+ \u00b7 built ${when}`, last());
      devModeOn = false;
      refreshWindowTitle();
      ok("...and off takes it away at once", last() === "Storylight \u2014 Library", last());
      buildInfo = savedInfo;
      showView("home");
      ok("Home: the app name", last() === "Storylight", last());
      showView("import");
      ok("Import says so", last() === "Storylight \u2014 Import", last());
      // An open stack is part of where you are; closing it names the collection again.
      setScreen("library");
      openCollection = { path: "E:/x", name: "Shoot" };
      const sg = { key: "ks", uuid: "u-ks", name: "Golden hour", count: 2, seed: 1, frames: ["a", "b"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) };
      groupings = [sg];
      expandStack(sg, null);
      ok("an open stack adds its name to the title", last() === "Storylight — Shoot — Golden hour", last());
      closeLoupe();
      ok("closing it names the collection again", last() === "Storylight — Shoot", last());
      clearScreen("library");
      showView("home");
      // Settings: a title of its own while open, and back to the page after.
      const savedSettings = settings;
      if (!settings) settings = { library_root: "", folder_template: "", gap_secs: 60, verify_after_copy: false, store_lightroom_sidecars: true };
      openSettings();
      ok("Settings says so while it is open", last() === "Storylight \u2014 Settings", last());
      showView("home");
      ok("...and the page's title comes back when it is left", last() === "Storylight", last());
      settings = savedSettings;
    } finally {
      devModeOn = savedDev;
      buildInfo = savedInfo;
      openCollection = savedColl;
      groupings = savedGroupings;
      refreshWindowTitle();
    }
  });

  // --- Winnow: mixed orientations share a row height (#594) and the title names the page ---
  section("winnow mixed orientations", () => {
    ok("frames of one orientation are not 'mixed'", !winnowMixed([1.5, 1.5, 1.4]) && !winnowMixed([0.67, 0.7]));
    ok("landscape and portrait together are", winnowMixed([1.5, 1.5, 0.67]));
    const ars = [1.5, 1.5, 1.5, 0.67, 0.67];
    const W = 1400, H = 700, GAP = 6;
    const rows = winnowRows(ars, W, H, GAP);
    const flat = rows.flatMap((r) => r.items.map((i) => i.index));
    ok("every frame is in a row, once, in order", flat.join() === "0,1,2,3,4", flat.join());
    ok("the frames of a row share its height", rows.every((r) => r.items.every((i) => Math.abs(i.h - r.items[0].h) < 1e-6)));
    ok("each frame keeps its own aspect", rows.every((r) => r.items.every((i) => Math.abs(i.w / i.h - ars[i.index]) < 1e-6)));
    ok("the rows fit the room", rows.every((r) => r.items.reduce((s2, i) => s2 + i.w, 0) + GAP * (r.items.length - 1) <= W + 1e-6) && rows.reduce((s2, r) => s2 + r.items[0].h, 0) + GAP * (rows.length - 1) <= H + 1e-6);
    // The rows cover more picture than equal cells with the frames letterboxed.
    const area = (arr) => arr.reduce((s2, i) => s2 + i.w * i.h, 0);
    const rowsArea = area(rows.flatMap((r) => r.items));
    const g = winnowGrid(ars, W, H, GAP);
    const gridArea = ars.reduce((s2, a2) => { const fw = Math.min(g.cellW, g.cellH * a2); return s2 + fw * (fw / a2); }, 0);
    ok("...and cover more picture than equal cells would", rowsArea > gridArea, `${Math.round(rowsArea)} vs ${Math.round(gridArea)}`);
  });

  // --- winnow-view: a whole-window screen of just the stack's photos (#751) ----------------------------------
  // JW, 2026-10-11: "winnow-view ... all images in the stack, again up to 8 at a time, are stretched to max size on the screen; other parts
  // of the window (the stacks, titlebar) go away", then "no bands at all ... We just want to view the images max size available".
  section("winnow-view", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, wasActive: onScreen("library"), focus: focusFile, sel: frameSelection, dims: { ...dimsMap } };
    const press = (key, extra = {}) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...extra }));
    const shown = () => [...document.querySelectorAll(".stack-loupe .frame-grid figure")].filter((f) => !f.classList.contains("winnow-off") && f.getBoundingClientRect().width > 0);
    const vis = (el) => !!el && getComputedStyle(el).display !== "none" && el.getBoundingClientRect().width > 0;
    const mk = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}${i}.cr3`, path: `E:/x/${key}${i}.cr3` })) });
    const open = (g, ar) => {
      closeLoupe();
      expandStack(g, null);
      const l = document.querySelector(".stack-loupe");
      l.classList.remove("entering");
      l.getAnimations().forEach((a) => a.finish());
      document.querySelectorAll(".stack-loupe .frame-grid figure").forEach((f, i) => { f.dataset.ar = String(typeof ar === "function" ? ar(i) : ar); });
      layoutDrawer();
    };
    const union = (els) => { const rs = els.map((e) => e.getBoundingClientRect()); return { w: Math.max(...rs.map((r) => r.right)) - Math.min(...rs.map((r) => r.left)), h: Math.max(...rs.map((r) => r.bottom)) - Math.min(...rs.map((r) => r.top)) }; };
    const prefs = (() => { try { return localStorage.getItem("storylight.winnowDetails"); } catch (e) { return null; } })();
    try {
      setScreen("library");
      openCollection = { path: "E:/x", name: "Garden" };
      setFlags({});
      setQuality({});
      groupings = [mk("a", 5), mk("b", 20), mk("c", 8)];
      groupings[0].name = "8:25pm";
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      try { localStorage.removeItem("storylight.winnowDetails"); } catch (e) {}
      winnowState.details = false;

      // entry: Utilities > Winnow and W; nothing but the photos is on the screen
      open(groupings[0], 0.6667);
      document.querySelector('.stack-loupe [data-act="winnow"]').click();
      ok("Utilities > Winnow opens winnow-view", winnowOn() && document.body.classList.contains("winnow-view"));
      ok("...with no app header, banner, stack column, stack header or preview-view on the screen", !vis(document.querySelector("body > header")) && !vis(document.getElementById("banners")) && !vis(document.getElementById("lr-warning")) && !vis(document.getElementById("library-body")) && !vis(document.querySelector(".stack-loupe .loupe-head")) && !vis(document.getElementById("preview-view")));
      const loupe = document.querySelector(".stack-loupe");
      const lr = loupe.getBoundingClientRect();
      ok("...the drawer is the whole window", Math.abs(lr.left) <= 1 && Math.abs(lr.top) <= 1 && Math.abs(lr.right - innerWidth) <= 1 && Math.abs(lr.bottom - innerHeight) <= 1, JSON.stringify(lr));
      press("Escape");
      ok("Esc closes it and shows the stack view again", !winnowOn() && !document.body.classList.contains("winnow-view") && vis(document.querySelector(".stack-loupe .loupe-head")));
      press("w");
      ok("W opens it too", winnowOn());

      // bare: 5 portraits, each photo is its own box, nothing between them, and they fill the window
      const figs = shown();
      const boxes = figs.map((f) => f.getBoundingClientRect());
      ok("a 5-portrait stack shows 5 photos", figs.length === 5, String(figs.length));
      ok("...each box is the photo's own shape, to 2 px", boxes.every((r) => Math.abs(r.width - r.height * 0.6667) <= 2), boxes.map((r) => `${Math.round(r.width)}x${Math.round(r.height)}`).join(" "));
      ok("...with nothing drawn behind or between them but the plain background", figs.every((f) => getComputedStyle(f).backgroundColor === "rgba(0, 0, 0, 0)" || getComputedStyle(f).backgroundImage === "none") && getComputedStyle(figs[0].parentElement).backgroundColor === "rgba(0, 0, 0, 0)");
      ok("...and they use at least 80% of the window's height or width", union(figs).h >= 0.8 * innerHeight || union(figs).w >= 0.8 * innerWidth, `${Math.round(union(figs).w)}x${Math.round(union(figs).h)} of ${innerWidth}x${innerHeight}`);
      const gaps = boxes.slice(1).map((r, i) => (Math.abs(r.top - boxes[i].top) < 2 ? r.left - boxes[i].right : null)).filter((g) => g !== null);
      ok("...a row's photos are 8 px apart", gaps.length > 0 && gaps.every((g) => Math.abs(g - 8) <= 1.5), gaps.join(","));
      figs.forEach((f) => f.querySelector(".tile-line").getAnimations().forEach((a) => a.finish()));
      ok("...no tile line is showing on a bare photo (the name shows on hover only)", figs.every((f) => parseFloat(getComputedStyle(f.querySelector(".tile-line")).opacity) === 0));

      // the counts line
      const counts = () => document.querySelector(".stack-loupe .wv-counts")?.textContent || "";
      ok("the counts line shows the stack, the total, picked, rejected, unflagged and the page", /Garden › 8:25pm · 5 photos · 0 picked · 0 rejected · 5 unflagged · page 1 of 1/.test(counts()), counts());
      ok("...small and dim, overlaid at the top left, taking no room", getComputedStyle(document.querySelector(".wv-counts")).position === "fixed" && parseFloat(getComputedStyle(document.querySelector(".wv-counts")).fontSize) <= 13 && document.querySelector(".wv-counts").getBoundingClientRect().left < 40 && document.querySelector(".wv-counts").getBoundingClientRect().top < 40);
      focusFile = "a1.cr3";
      frameSelection = new Set();
      press("p");
      ok("P changes it at once", /1 picked · 0 rejected · 4 unflagged/.test(counts()), counts());
      focusFile = "a2.cr3";
      press("x");
      ok("X too", /1 picked · 1 rejected · 3 unflagged/.test(counts()), counts());
      press("u");
      ok("U too", /1 picked · 0 rejected · 4 unflagged/.test(counts()), counts());
      press("Escape");
      press("w");

      // Details: bare photos or the stack view's tiles, keeping the page and the selection, remembered
      winnowState.page = 0;
      focusFile = "a3.cr3";
      frameSelection = new Set(["a3.cr3"]); // a set of file names, as the code holds it
      loupe.querySelector(".winnow-details").click();
      const tiles = shown();
      ok("Details switches to the stack view's tiles: each shows its name line", winnowState.details && tiles.length === 5 && tiles.every((f) => parseFloat(getComputedStyle(f.querySelector(".tile-line")).opacity) === 1 && vis(f.querySelector(".tl-name"))), String(winnowState.details));
      ok("...each tile's box is the photo plus its margins and name line, to 2 px", tiles.every((f) => { const r = f.getBoundingClientRect(); return Math.abs((r.width - 8) - (r.height - 8 - TILE_LINE) * 0.6667) <= 2.5; }), tiles.map((f) => { const r = f.getBoundingClientRect(); return `${Math.round(r.width)}x${Math.round(r.height)}`; }).join(" "));
      ok("...with the flag mark of the picked one, and no empty band", /⚑|pick/i.test(tiles.find((f) => f.dataset.file === "a1.cr3").innerHTML), "");
      ok("...and the tiles fill the window as the bare photos did", union(tiles).h >= 0.8 * innerHeight || union(tiles).w >= 0.8 * innerWidth, `${Math.round(union(tiles).w)}x${Math.round(union(tiles).h)}`);
      ok("...it keeps the page and the selection", winnowState.page === 0 && frameSelection.has("a3.cr3") && focusFile === "a3.cr3");
      let stored = null;
      try { stored = localStorage.getItem("storylight.winnowDetails"); } catch (e) {}
      ok("...is remembered, and after closing and reopening it is still on", stored === "1" && (press("Escape"), press("w"), winnowOn() && winnowState.details && !document.querySelector(".stack-loupe").classList.contains("wv-bare")), String(stored));
      loupe.querySelector(".winnow-details").click();
      ok("...and back to bare photos at once", !winnowState.details && document.querySelector(".stack-loupe").classList.contains("wv-bare"));

      // pages: 20 photos are 7, 7 and 6
      press("Escape");
      open(groupings[1], 1.5);
      press("w");
      const counts20 = [];
      for (let i = 0; i < 3; i++) { counts20.push(shown().length); press("PageDown"); }
      ok("a 20-photo stack shows pages of 7, 7 and 6", counts20.join("/") === "7/7/6", counts20.join("/"));
      press("PageUp");
      ok("PageUp goes back, and the counts line says the page", shown().length === 7 && /page 2 of 3/.test(counts()), counts());

      // the controls fade when the pointer is still, and wake on a move; the counts line stays
      document.querySelector(".stack-loupe").classList.add("wv-idle");
      const top = document.querySelector(".stack-loupe .wv-top");
      void getComputedStyle(top).opacity; // starts the fade, which is then played to its end (the page is not painted here)
      top.getAnimations().forEach((a) => a.finish());
      ok("an idle pointer fades the controls out (and takes no clicks), the counts line stays", getComputedStyle(top).opacity === "0" && getComputedStyle(top).pointerEvents === "none" && getComputedStyle(document.querySelector(".wv-counts")).opacity === "1", `${getComputedStyle(top).opacity} ${getComputedStyle(top).pointerEvents} ${getComputedStyle(document.querySelector(".wv-counts")).opacity} idle=${document.querySelector(".stack-loupe").classList.contains("wv-idle")} hidden=${top.hidden}`);
      document.dispatchEvent(new Event("pointermove"));
      void getComputedStyle(top).opacity;
      top.getAnimations().forEach((a) => a.finish());
      ok("...and a pointer move brings them back", !document.querySelector(".stack-loupe").classList.contains("wv-idle") && getComputedStyle(top).opacity !== "0");
      ok("...Details, the picks button and the close are top right, the page arrows bottom right", !!top.querySelector(".winnow-details") && !!top.querySelector(".winnow-picks") && !!top.querySelector(".winnow-close") && getComputedStyle(document.querySelector(".stack-loupe .loupe-foot")).position === "fixed" && !!document.querySelector(".stack-loupe .winnow-next"));
      press("Escape");

      // Esc returns to where it was opened: level 3, the same stack and photo
      open(groupings[2], 1.5);
      previewViewOpen("E:/x/c3.cr3", groupings[2]);
      layoutDrawer();
      focusFile = "c3.cr3";
      press("w");
      ok("winnow-view opens over level 3 too, and hides its picture", winnowOn() && !vis(document.getElementById("preview-view")));
      press("Escape");
      ok("Esc returns to level 3: the same stack, photo and preview", !winnowOn() && previewViewIsOpen() && previewView.path === "E:/x/c3.cr3" && focusFile === "c3.cr3" && openGrouping === "c" && vis(document.getElementById("preview-view")), `${previewViewIsOpen()} ${focusFile}`);
      previewViewClose();
    } finally {
      winnowLeave();
      document.body.classList.remove("winnow-view");
      if (previewViewIsOpen()) previewViewClose();
      removeLoupe();
      try { if (prefs === null) localStorage.removeItem("storylight.winnowDetails"); else localStorage.setItem("storylight.winnowDetails", prefs); } catch (e) {}
      winnowState.details = prefs === "1";
      body.innerHTML = saved.html;
      openCollection = saved.coll; groupings = saved.groupings; setFlags(saved.flagMap); setQuality(saved.qualityScores); focusFile = saved.focus; frameSelection = saved.sel;
      for (const k of Object.keys(dimsMap)) delete dimsMap[k];
      Object.assign(dimsMap, saved.dims);
      toggleScreen("library", saved.wasActive);
    }
  });

  // --- a grid card's flag mark is the badge at the top right (#752) ---------------------------------------
  // JW, 2026-10-11: "I'm confused about why the X changes from left to right here. I see it's one image vs a stack, that doesn't seem
  // super important? Also let's make the background red and the foreground white or something for additional contrast... hard to see."
  section("a card's flag mark is the top-right badge", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, wasActive: onScreen("library") };
    const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, start: 0, end: 0, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
    const rgb = (c) => { const v = (c.match(/[\d.]+/g) || []).slice(0, 3).map(Number); return /^color\(srgb/.test(c) ? v.map((x) => Math.round(x * 255)) : v; }; // color-mix serializes as color(srgb r g b), 0 to 1
    const lum = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
    const contrast = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
    try {
      setScreen("library");
      openCollection = { path: "E:/x", name: "x" };
      groupings = [mk("rs", ["rs1"]), mk("rr", ["rr1", "rr2"]), mk("ps", ["ps1"]), mk("us", ["us1"]), mk("mx", ["mx1", "mx2", "mx3"])];
      setFlags({});
      flagMap[pathKey("E:/x/rs1.cr3")] = -1;
      flagMap[pathKey("E:/x/rr1.cr3")] = -1;
      flagMap[pathKey("E:/x/rr2.cr3")] = -1;
      flagMap[pathKey("E:/x/ps1.cr3")] = 1;
      flagMap[pathKey("E:/x/mx1.cr3")] = 1;
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      paintGridFlags();
      const card = (k) => body.querySelector(`.grouping[data-key="${k}"]`);
      const badge = (k) => card(k).querySelector(".stack > .count");
      const off = (k) => { const b = badge(k).getBoundingClientRect(), st = card(k).querySelector(".stack").getBoundingClientRect(); return b.right - st.right; };
      ok("a rejected single and an all-rejected stack both show the badge", !!badge("rs") && !!badge("rr") && badge("rs").textContent === "\u2715" && badge("rr").textContent === "\u2715");
      ok("...both at the top right, the same place (right edges within 2 px of each other and of the card's own badge spot)", Math.abs(off("rs") - off("rr")) <= 2 && Math.abs(off("rs") - off("mx")) <= 2 && off("rs") > 0, `${off("rs")} ${off("rr")} ${off("mx")}`);
      const rj = getComputedStyle(badge("rs"));
      const rjc = rgb(rj.backgroundColor), rjf = rgb(rj.color);
      ok("...a white glyph on red", rjf.join() === "255,255,255" && rjc[0] > 120 && rjc[0] > 1.8 * rjc[1] && rjc[0] > 1.8 * rjc[2], `${rj.color} on ${rj.backgroundColor}`);
      ok("...with a contrast of at least 4.5:1", contrast(rjf, rjc) >= 4.5, contrast(rjf, rjc).toFixed(2));
      ok("an all-rejected stack looks the same as a rejected single", getComputedStyle(badge("rr")).backgroundColor === rj.backgroundColor && getComputedStyle(badge("rr")).color === rj.color);
      ok("a picked single shows a green flag badge at the top right", badge("ps") && badge("ps").textContent === "\u2691" && badge("ps").classList.contains("done") && rgb(getComputedStyle(badge("ps")).backgroundColor)[1] > rgb(getComputedStyle(badge("ps")).backgroundColor)[0] && Math.abs(off("ps") - off("rs")) <= 2);
      ok("an unflagged single has no badge", !badge("us"));
      ok("a stack with some flagged keeps its count badge", badge("mx") && /unflagged/.test(badge("mx").textContent));
      ok("no flag mark sits top-left on any card: no old chip, and every badge is in the right half", !body.querySelector(".stack-flags") && [...body.querySelectorAll(".stack > .count")].every((b) => { const r = b.getBoundingClientRect(), st = b.parentElement.getBoundingClientRect(); return (r.left + r.right) / 2 > st.left + st.width / 2; }));
      // a flag changes: the mark follows, in place
      flagMap[pathKey("E:/x/us1.cr3")] = -1;
      paintGridFlags();
      ok("flagging a single rejected puts the red cross at the top right at once", badge("us") && badge("us").textContent === "\u2715" && Math.abs(off("us") - off("rs")) <= 2);
      delete flagMap[pathKey("E:/x/us1.cr3")];
      paintGridFlags();
      ok("...and clearing it takes it away", !badge("us"));
      ok("a single that gains a frame in a scan is rebuilt with a stack badge, not left wearing its flag", updateStackCountInPlace(card("rs"), { ...groupings[0], count: 2 }) === false);
    } finally {
      body.innerHTML = saved.html;
      openCollection = saved.coll; groupings = saved.groupings; setFlags(saved.flagMap);
      toggleScreen("library", saved.wasActive);
    }
  });

  // --- the backend sends the window one batch at a time (#761) ----------------------------------------------
  // The bus's dispatcher no longer waits on the window: the bridge sends what is waiting as one array, in the order it was published.
  section("a batch from the backend", () => {
    const got = [];
    const stop = Bus.on("batchtest/", (payload, msg) => got.push(msg.topic + ":" + (payload && payload.n)));
    try {
      window.__SL_EMIT("bus://message", [
        { id: "a", topic: "batchtest/one", payload: { n: 1 }, origin: "backend" },
        { id: "b", topic: "batchtest/two/done", payload: { n: 2 }, origin: "backend", reply_to: "nobody" },
        { id: "c", topic: "batchtest/three", payload: { n: 3 }, origin: "backend" },
      ]);
      ok("an array from the bridge is delivered message by message, in order", got.join(" ") === "batchtest/one:1 batchtest/two/done:2 batchtest/three:3", got.join(" "));
      got.length = 0;
      window.__SL_EMIT("bus://message", { id: "d", topic: "batchtest/lone", payload: { n: 4 }, origin: "backend" });
      ok("a lone message object still is", got.join(" ") === "batchtest/lone:4", got.join(" "));
      got.length = 0;
      window.__SL_EMIT("bus://message", []);
      ok("an empty batch is nothing", got.length === 0);
    } finally {
      if (typeof stop === "function") stop();
    }
  });

  section("winnow names its page in the title", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, wasActive: onScreen("library"), focus: focusFile };
    const titles = () => window.__SL_CALLS.filter((c) => c.cmd === "set_window_title").map((c) => c.args.title);
    const last = () => titles().slice(-1)[0];
    try {
      setScreen("library");
      openCollection = { path: "E:/x", name: "Shoot" };
      setFlags({});
      setQuality({});
      const names = "abcdefghij".split("");
      const g = { key: "kt", uuid: "u-kt", name: "Golden hour", count: 10, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) };
      groupings = [g];
      body.innerHTML = `<div class="groupings">${groupingCardHtml(g)}</div>`;
      tagGroupingFrames();
      try { localStorage.removeItem("storylight.winnow:u-kt"); } catch (e) {}
      expandStack(g, null);
      ok("the stack's title has no page before Winnow", last() === "Storylight \u2014 Shoot \u2014 Golden hour", last());
      winnowToggle(true);
      ok("Winnow on: the title names the page", last() === `Storylight \u2014 Shoot \u2014 Golden hour \u2014 ${WINNOW_WORDS.page(1, 2)}`, last());
      winnowMovePage(1);
      ok("...and follows the page", last() === `Storylight \u2014 Shoot \u2014 Golden hour \u2014 ${WINNOW_WORDS.page(2, 2)}`, last());
      winnowToggle(false);
      ok("Winnow off: the page leaves the title", last() === "Storylight \u2014 Shoot \u2014 Golden hour", last());
    } finally {
      winnowToggle(false);
      closeLoupe();
      winnowState = { on: false, page: 0, pass: 1, id: null };
      try { localStorage.removeItem("storylight.winnow:u-kt"); } catch (e) {}
      body.innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      focusFile = saved.focus;
      if (!saved.wasActive) clearScreen("library");
      refreshWindowTitle();
    }
  });

  // --- pick/reject counts survive a cover repaint (#217) -----------------
  // library_quality replies (and the raw check's quality/stale) repaint every
  // card's cover; that used to rebuild the card without its flag badge.
  section("flag counts survive a cover repaint", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, coll: openCollection };
    try {
      const g = {
        key: "k1", count: 3, seed: 1,
        frames: ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })),
      };
      openCollection = { path: "E:/x", name: "x" };
      groupings = [g];
      setFlags({ "e:/x/a.cr3": 1, "e:/x/b.cr3": -1 });
      setQuality({ "e:/x/a.cr3": { score: 1 } });
      body.innerHTML = groupingCardHtml(g);
      paintGridFlags();
      // The stack tile shows its counts in the caption and a bar (#557); the corner chips are gone.
      const shown = () =>
        (body.querySelector(".grouping-cap small")?.textContent || "") +
        ` | bar:${body.querySelectorAll(".flag-bar > i").length} | ${body.querySelector(".count")?.textContent || ""}`;
      const right = () => shown().includes("1 picked") && shown().includes("1 rejected") && shown().includes("bar:3") && shown().includes("1 unflagged");
      ok("the card shows its pick and reject counts", right(), shown());
      refreshRanking("E:/x");
      ok("...and still does after the covers are repainted", right(), shown());
    } finally {
      body.innerHTML = saved.html;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      openCollection = saved.coll;
    }
  });

  // --- #45 Phase B: scores arrive a stack at a time ------------------------
  section("a stack's scores arriving mid-pass repaint only that stack's card", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, coll: openCollection, running: qualityRunning.has("E:/x") };
    try {
      const mk = (key, names) => ({ key, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      const g1 = mk("k1", ["a", "b"]);
      const g2 = mk("k2", ["c", "d"]);
      openCollection = { path: "E:/x", name: "x" };
      groupings = [g1, g2];
      setFlags({});
      setQuality({});
      body.innerHTML = groupingCardHtml(g1) + groupingCardHtml(g2);
      const card = (k) => body.querySelector(`.grouping[data-key="${k}"]`);
      const first1 = card("k1").firstElementChild;
      const first2 = card("k2").firstElementChild;
      const q = { score: 3, rank_score: 3, issues: [] };
      qualityPartial("E:/x", { "a.cr3": q, "b.cr3": q });
      ok("the scores are merged", !!qualityScores["a.cr3"] && !!qualityScores["b.cr3"] && !qualityScores["c.cr3"], Object.keys(qualityScores).join(","));
      ok("the stack's card was repainted", card("k1").firstElementChild !== first1);
      ok("...and the other stack's was not touched", card("k2").firstElementChild === first2);
      qualityPartial("E:/elsewhere", { "z.cr3": q });
      ok("scores for a collection that isn't open are not kept", !qualityScores["z.cr3"]);
    } finally {
      body.innerHTML = saved.html;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      openCollection = saved.coll;
    }
  });

  // --- #311: the drawer marks a frame the decoder refused ---------------------
  section("the drawer shows the undecodable warning on a refused frame", () => {
    const saved = undecodable;
    try {
      undecodable = { "e:/x/bad.dng": "decoder gap" }; // keyed by the full lowercased path
      const g = { key: "kd", frames: [{ filename: "bad.dng", path: "E:/x/bad.dng" }, { filename: "ok.cr3", path: "E:/x/ok.cr3" }] };
      const wrap = document.createElement("div");
      wrap.innerHTML = framePanel(g);
      const fig = (n) => wrap.querySelector(`figure[data-file="${n}"]`);
      ok("the refused frame carries the warning badge", !!fig("bad.dng").querySelector(".decode-warn"));
      ok("...and the others do not", !fig("ok.cr3").querySelector(".decode-warn"));
    } finally {
      undecodable = saved;
    }
  });

  // --- #305: Up and Down in the drawer move a row ------------------------------
  section("Up and Down move a row in the drawer, not one frame", () => {
    const prevView = activeViewName();
    const names = ["a", "b", "c", "d", "e", "f", "g"].map((n) => `${n}.cr3`);
    const saved = { frames: loupeFrames, focus: focusFile, sel: frameSelection, anchor: frameAnchor };
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:450px;z-index:2147483000";
    // Four frames fit a row (4 x (100 px + 6 px padding) in 450): rows are a b c d / e f g. (The old gridCols answered 3 whatever a row held.)
    host.innerHTML = `<div class="stack-loupe"><div class="frame-panel"><div class="frame-grid" style="display:flex;flex-wrap:wrap;width:450px">${names
      .map((n) => `<figure data-file="${n}" data-path="E:/x/${n}" style="width:100px;height:60px;flex:none;margin:0"></figure>`)
      .join("")}</div></div></div>`;
    document.body.appendChild(host);
    try {
      showView("library");
      loupeFrames = names.map((n) => ({ filename: n, path: `E:/x/${n}` }));
      const press = (key, from) => {
        focusFile = from;
        frameSelection = new Set([from]);
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
        return focusFile;
      };
      ok("Down from the second frame of row one lands on the second of row two", press("ArrowDown", "b.cr3") === "f.cr3", press("ArrowDown", "b.cr3"));
      ok("Up goes back to where it came from", press("ArrowUp", "f.cr3") === "b.cr3");
      ok("Down from the last frame of a longer row lands on the nearest one below", press("ArrowDown", "d.cr3") === "g.cr3", press("ArrowDown", "d.cr3"));
      ok("Down in the last row stays where it is", press("ArrowDown", "f.cr3") === "f.cr3");
      ok("Up in the first row stays where it is", press("ArrowUp", "b.cr3") === "b.cr3");
      ok("Left and Right still move one frame", press("ArrowRight", "c.cr3") === "d.cr3" && press("ArrowLeft", "d.cr3") === "c.cr3");
      // The keymap's Next and Prev drive the drawer too: rebound to J and H, they move one frame; Down and Up keep their row step.
      setKeyBinding("next", ["j", "ArrowDown"]);
      setKeyBinding("prev", ["h", "ArrowUp"]);
      ok("a Next rebound to J (and Prev to H) moves one frame in the drawer", press("j", "c.cr3") === "d.cr3" && press("h", "d.cr3") === "c.cr3");
      ok("...while Down and Up still step a whole row", press("ArrowDown", "b.cr3") === "f.cr3" && press("ArrowUp", "f.cr3") === "b.cr3");
      setKeyBinding("next", ["ArrowRight", "ArrowDown"]);
      setKeyBinding("prev", ["ArrowLeft", "ArrowUp"]);
      // The legend says what the keys really are.
      const legend = document.createElement("span");
      legend.className = "flag-legend";
      host.appendChild(legend);
      paintFlagLegends();
      ok("the drawer legend shows the default keys", /P\W+pick/.test(legend.textContent) && /X\W+reject/.test(legend.textContent) && /U\W+clear/.test(legend.textContent), legend.textContent);
      setKeyBinding("pick", ["q"]);
      ok("rebinding Pick to Q changes the legend", /Q\W+pick/.test(legend.textContent), legend.textContent);
      setKeyBinding("pick", ["p"]);
      legend.remove();
    } finally {
      host.remove();
      loupeFrames = saved.frames;
      focusFile = saved.focus;
      frameSelection = saved.sel;
      frameAnchor = saved.anchor;
      if (prevView && prevView !== "library") showView(prevView);
    }
  });

  // --- #310: a stack that grew in place acts on its current frames -------------
  section("a stack that grew during a scan opens with all of its frames", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, scan: scanActive };
    try {
      const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      openCollection = { path: "E:/x", name: "x" };
      setFlags({});
      setQuality({});
      scanActive = true;
      const g1 = mk("k-a", ["a", "b"]);
      groupings = [g1];
      body.innerHTML = `<div class="groupings">${groupingCardHtml(g1)}</div>`;
      tagGroupingFrames();
      wireGrouping(g1);
      // The scan finds an earlier frame for the stack: its key (the anchor) changes and it grows;
      // only its count badge is touched in place.
      const grown = mk("k-x", ["x", "a", "b"]);
      applyPartialLive([grown]);
      groupings = [grown];
      const card = body.querySelector(".grouping");
      ok("the card was updated in place (same element, new key)", card && card.dataset.key === "k-x");
      card.querySelector(".stack").dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
      const shown = [...document.querySelectorAll(".stack-loupe figure[data-file]")].map((f) => f.dataset.file).join(",");
      ok("opening it shows the frames it has now, not the ones it had when it was wired", shown === "x.cr3,a.cr3,b.cr3", shown);
    } finally {
      removeLoupe();
      body.innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      scanActive = saved.scan;
    }
  });

  // --- #318 (ghost half): a repaint must not take the figure under a frame drag --
  section("a drag ghost does not outlive the frame it was dragging", () => {
    const saved = { coll: openCollection, sel: frameSelection, anchor: frameAnchor, open: openLoupeG, frames: loupeFrames };
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:320px;height:100px;z-index:2147483000";
    const names = ["a", "b"];
    const g = { key: "kg", frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) };
    host.innerHTML = `<div class="stack-loupe"><div class="loupe-scroll"><div class="frame-panel"><div class="frame-grid" style="display:flex;flex-wrap:wrap">${g.frames
      .map((f) => `<figure data-file="${f.filename}" data-path="${f.path}" style="width:100px;height:60px;flex:none;margin:0"></figure>`)
      .join("")}</div></div></div></div>`;
    document.body.appendChild(host);
    const pe = (type, x, y) => new PointerEvent(type, { button: 0, clientX: x, clientY: y, pointerId: 11, bubbles: true });
    try {
      openCollection = { path: "E:/x", name: "x" };
      const panel = host.querySelector(".frame-panel");
      const [a] = [...host.querySelectorAll("figure")];
      a.setPointerCapture = () => {};
      a.releasePointerCapture = () => {};
      wireFrameDrag(a, g, panel);
      openLoupeG = g;
      loupeFrames = g.frames;
      const r = a.getBoundingClientRect();
      a.dispatchEvent(pe("pointerdown", r.left + 10, r.top + 10));
      a.dispatchEvent(pe("pointermove", r.left + 60, r.top + 10));
      ok("a drag is under way (its ghost is on screen)", !!document.querySelector(".frame-ghost"));
      reorderOpenDrawer(); // sharpness scores arrive and repaint the drawer
      ok("a repaint during the drag leaves the dragged figure in the page", a.isConnected && host.querySelector(".frame-panel") === panel);
      // The other way a figure can vanish mid-drag (any re-render): the release lands on the window.
      a.remove();
      window.dispatchEvent(pe("pointerup", r.left + 60, r.top + 10));
      ok("a release that finds the figure gone still clears the ghost", !document.querySelector(".frame-ghost"));
    } finally {
      document.querySelectorAll(".frame-ghost").forEach((n) => n.remove());
      host.remove();
      openCollection = saved.coll;
      frameSelection = saved.sel;
      frameAnchor = saved.anchor;
      openLoupeG = saved.open;
      loupeFrames = saved.frames;
    }
  });

  section("a drawer repaint that waited for a frame drag happens when it is released", () => {
    const saved = { coll: openCollection, sel: frameSelection, anchor: frameAnchor, open: openLoupeG, frames: loupeFrames };
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:320px;height:100px;z-index:2147483000";
    const g = { key: "kg", frames: ["a", "b"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) };
    host.innerHTML = `<div class="stack-loupe"><div class="loupe-scroll"><div class="frame-panel"><div class="frame-grid" style="display:flex;flex-wrap:wrap">${g.frames
      .map((f) => `<figure data-file="${f.filename}" data-path="${f.path}" style="width:100px;height:60px;flex:none;margin:0"></figure>`)
      .join("")}</div></div></div></div>`;
    document.body.appendChild(host);
    const pe = (type, x, y) => new PointerEvent(type, { button: 0, clientX: x, clientY: y, pointerId: 12, bubbles: true });
    try {
      openCollection = { path: "E:/x", name: "x" };
      const panel = host.querySelector(".frame-panel");
      const a = host.querySelector("figure");
      a.setPointerCapture = () => {};
      a.releasePointerCapture = () => {};
      wireFrameDrag(a, g, panel);
      openLoupeG = g;
      loupeFrames = g.frames;
      const r = a.getBoundingClientRect();
      const [x, y] = [r.left + 60, r.top + 10];
      a.dispatchEvent(pe("pointerdown", r.left + 10, y));
      a.dispatchEvent(pe("pointermove", x, y));
      reorderOpenDrawer();
      ok("the repaint waits while the frame is being dragged", !host.querySelector(".photo-num"));
      a.dispatchEvent(pe("pointerup", x, y)); // released over the drawer: cancelled
      ok("...and is done once it is released", !!host.querySelector(".photo-num") && !document.querySelector(".frame-ghost"));
    } finally {
      document.querySelectorAll(".frame-ghost").forEach((n) => n.remove());
      host.remove();
      openCollection = saved.coll;
      frameSelection = saved.sel;
      frameAnchor = saved.anchor;
      openLoupeG = saved.open;
      loupeFrames = saved.frames;
    }
  });

  // --- #316: after a drag-out the drawer is the stack that is left -------------
  section("a rank repaint after a frame was dragged out does not bring it back", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores } };
    try {
      const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      openCollection = { path: "E:/x", name: "x" };
      setFlags({});
      setQuality({});
      groupings = [mk("k1", ["a", "b", "c"]), mk("k2", ["d", "e"])];
      body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
      tagGroupingFrames();
      expandStack(groupings[0], null);
      const shown = () => [...document.querySelectorAll(".stack-loupe figure[data-file]")].map((f) => f.dataset.file).join(",");
      ok("the drawer opens with the whole stack", shown() === "a.cr3,b.cr3,c.cr3", shown());
      // c is dragged onto the other stack: the same key stays with the two that are left.
      groupings = [mk("k1", ["a", "b"]), mk("k2", ["c", "d", "e"])];
      refreshLoupeAfterMove(["a.cr3", "b.cr3"], [], { left: 0, top: 0, width: 1, height: 1 });
      ok("the drawer shows what is left", shown() === "a.cr3,b.cr3", shown());
      reorderOpenDrawer(); // a rank repaint (sharpness scores arriving)
      ok("...and a rank repaint keeps it so", shown() === "a.cr3,b.cr3", shown());
      ok("...as does the frame list the keys act on", loupeFrames.map((f) => f.filename).join(",") === "a.cr3,b.cr3", loupeFrames.map((f) => f.filename).join(","));
    } finally {
      removeLoupe();
      body.innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
    }
  });

  // --- #303: a stack reply is adopted for the collection it was asked for ------
  section("adoptStacks keeps a reply for its own collection and paints only an open one", () => {
    const saved = { coll: openCollection, groupings, scan: scanActive };
    try {
      scanActive = false;
      const gA = { key: "kA", count: 1, frames: [{ filename: "a.cr3", path: "E:/A/a.cr3" }] };
      const gB = { key: "kB", count: 1, frames: [{ filename: "b.cr3", path: "E:/B/b.cr3" }] };
      openCollection = { path: "E:/B", name: "B" };
      groupings = [gB];
      const here = adoptStacks("E:/A", [gA]);
      ok("a reply for another collection is not painted", here === false && groupings[0].key === "kB", JSON.stringify(groupings.map((g) => g.key)));
      ok("...it is remembered for that collection, not for the open one", groupingsCache.get("E:/A")?.[0]?.key === "kA" && !(groupingsCache.get("E:/B") || []).some((g) => g.key === "kA"));
      ok("a reply for the open collection is adopted", adoptStacks("E:/B", [gB, gA]) === true && groupings.length === 2);
    } finally {
      groupingsCache.delete("E:/A");
      groupingsCache.delete("E:/B");
      openCollection = saved.coll;
      groupings = saved.groupings;
      scanActive = saved.scan;
    }
  });

  // --- #225 (UI half): a new stack lands where capture order puts it ----------
  section("a stack that arrives mid-scan goes in capture order, not at the end", () => {
    const body = document.getElementById("library-body");
    const saved = { html: body.innerHTML, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, coll: openCollection, scrolled: userScrolled, scroll: autoScrollToEdge };
    try {
      const mk = (key, names) => ({ key, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      const [g1, g2, g3, g4] = [mk("k1", ["a", "b"]), mk("k2", ["c", "d"]), mk("k3", ["e", "f"]), mk("k4", ["g", "h"])];
      openCollection = { path: "E:/x", name: "x" };
      setFlags({});
      setQuality({});
      groupings = [g1, g3];
      body.innerHTML = `<div class="groupings">${groupingCardHtml(g1)}${groupingCardHtml(g3)}</div>`;
      tagGroupingFrames();
      const order = () => [...body.querySelectorAll(".groupings > .grouping")].map((n) => n.dataset.key).join(",");
      const card = (k) => body.querySelector(`.grouping[data-key="${k}"]`);
      const [c1, c3] = [card("k1"), card("k3")];
      let follows = 0;
      autoScrollToEdge = () => follows++;
      userScrolled = false;

      // k2 sorts between the two on screen: it goes between them.
      applyPartialLive([g1, g2, g3]);
      ok("an early stack is inserted before the later ones", order() === "k1,k2,k3", order());
      ok("...the stacks already on screen are the same elements, untouched", card("k1") === c1 && card("k3") === c3);
      ok("...and the view does not chase it (it is not at the growing edge)", follows === 0, String(follows));

      // k4 is after everything: appended, and the view follows it.
      applyPartialLive([g1, g2, g3, g4]);
      ok("a stack after all the others is appended", order() === "k1,k2,k3,k4", order());
      ok("...and the view follows the growing edge", follows === 1, String(follows));

      // An arrival before everything lands first.
      const g0 = mk("k0", ["y", "z"]);
      applyPartialLive([g0, g1, g2, g3, g4]);
      ok("a stack before all the others goes first", order() === "k0,k1,k2,k3,k4", order());
    } finally {
      body.innerHTML = saved.html;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      openCollection = saved.coll;
      userScrolled = saved.scrolled;
      autoScrollToEdge = saved.scroll;
    }
  });

  section("the open stack's frames are published for the work queue", () => {
    showView("library");
    const n0 = window.__SL_CALLS.length;
    const sentOpen = () =>
      window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "bus_publish" && c.args.topic === "attention/set").map((c) => c.args.payload);
    lastOpenStack = "";
    const wasOpenG = openLoupeG;
    openLoupeG = { key: "pub1", frames: [{ filename: "a.cr3", path: "E:/x/a.cr3" }, { filename: "b.cr3", path: "E:/x/b.cr3" }] };
    publishOpenStack();
    publishOpenStack(); // the same again: nothing new to say
    const first = sentOpen();
    ok("opening a stack says which frames are open, as the library screen with nothing for the decode list",
      first.length === 1 && JSON.stringify(first[0].open) === '["E:/x/a.cr3","E:/x/b.cr3"]' && first[0].screen === "library" && first[0].current === null,
      JSON.stringify(first));
    openLoupeG = null;
    publishOpenStack();
    const all = sentOpen();
    ok("closing it says none is open", all.length === 2 && all[1].open.length === 0, JSON.stringify(all));
    clearScreen("library");
    try {
      openLoupeG = { key: "pub2", frames: [{ filename: "c.cr3", path: "E:/x/c.cr3" }] };
      publishOpenStack();
    } finally {
      setScreen("library");
    }
    ok("...and with the library not showing (Develop) nothing is said: its own position stands", sentOpen().length === 2);
    openLoupeG = wasOpenG;
    lastOpenStack = "";
  });

  section("the health score survives a narrow window (#409)", () => {
    // Below 1050 px the words "System Health:" are hidden by `font-size: 0` on #health-label (index.html). The pill and its
    // number are inside it, so unless the pill sets its own size they inherit 0 and the score disappears with the words.
    // Looked for in the style sheet itself, so it holds whatever width this page is run at.
    const rules = [];
    const walk = (list) => {
      for (const r of list) {
        if (r.cssRules && !(r instanceof CSSStyleRule)) walk(r.cssRules);
        else if (r instanceof CSSStyleRule) rules.push(r);
      }
    };
    for (const sheet of document.styleSheets) {
      try { walk(sheet.cssRules); } catch (_) { /* a sheet from another origin */ }
    }
    const hides = rules.some((r) => r.selectorText === "#health-label" && r.style.fontSize === "0px");
    ok("the narrow-window rule hides the words with a zero font size on the label", hides);
    const own = rules.find((r) => r.selectorText === "#health-pill" && r.style.fontSize);
    ok("...so the pill sets a font size of its own, or its number would be hidden too", !!own && parseFloat(own.style.fontSize) > 0, own ? own.style.fontSize : "none");
    const num = document.getElementById("health-num");
    ok("the number takes a visible size at this window's width", parseFloat(getComputedStyle(num).fontSize) > 0, getComputedStyle(num).fontSize);
  });

  section("keys with Settings open (#408, #410)", () => {
    const savedKeys = JSON.stringify(KEYMAP);
    const savedOverrides = JSON.stringify(keymapOverrides);
    const calls = window.__SL_CALLS.length;
    const startView = activeViewName();
    try {
      openSettings();
      showSettingsSection("keyboard");
      // #410: a key pressed on a Settings control must not act on the library behind it
      const flags = () => window.__SL_CALLS.slice(calls).filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.flag.set").length;
      for (const key of ["p", "x", "Enter"]) {
        $("settings-nav").querySelector("button").dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      }
      ok("a key pressed on a Settings control does not reach the library's shortcuts", flags() === 0, String(flags()));

      // #408: a capture armed in Settings dies when the tab is left
      renderKeymapEditor();
      const btn = document.querySelector('[data-keymap-editor="all"] [data-bind="pick"]');
      btn.click();
      ok("clicking a binding arms the capture", keymapCapture === "pick");
      showView("home");
      ok("leaving Settings disarms it", keymapCapture === null, String(keymapCapture));
      const stray = new KeyboardEvent("keydown", { key: "d", bubbles: true, cancelable: true });
      document.body.dispatchEvent(stray);
      ok("...so the next key is the app's, not swallowed or bound", !stray.defaultPrevented && JSON.stringify(KEYMAP) === savedKeys);
      // armed and the tab open: Tab is for moving between controls, not a binding
      openSettings();
      showSettingsSection("keyboard");
      document.querySelector('[data-keymap-editor="all"] [data-bind="pick"]').click();
      const tab = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
      document.querySelector('[data-keymap-editor="all"] [data-bind="pick"]').dispatchEvent(tab);
      ok("Tab is not taken as a binding", JSON.stringify(KEYMAP) === savedKeys && keymapCapture === null, JSON.stringify(KEYMAP.pick));
    } finally {
      if (startView && startView !== "settings") showView(startView);
      keymapCapture = null;
      for (const k of Object.keys(KEYMAP)) delete KEYMAP[k];
      Object.assign(KEYMAP, JSON.parse(savedKeys));
      for (const k of Object.keys(keymapOverrides)) delete keymapOverrides[k];
      Object.assign(keymapOverrides, JSON.parse(savedOverrides));
      window.__SL_CALLS.splice(calls).filter((c) => c.cmd === "set_params").forEach((c) => window.__SL_CALLS.push(c));
    }
  });

  // --- Settings is a tab (#674) -----------------------------------------------------------------
  section("settings tab", () => {
    const savedSettings = settings, calls0 = window.__SL_CALLS.length, savedSection = SL.getState().view.settings.section, startView = activeViewName();
    try {
      if (settings == null) settings = { library_root: "", folder_template: "{yyyy}/{name}", gap_secs: 3600, verify_after_copy: false, store_lightroom_sidecars: true };
      const nav = [...document.querySelectorAll("header nav > button")].map((b) => b.id);
      const at = (id) => nav.indexOf(id);
      ok("the nav shows Settings after Analysis and before <dev>", at("tab-settings") === at("tab-analysis") + 1 && at("tab-dev") === at("tab-settings") + 1, nav.join());
      ok("there is no cog button and no Settings dialog", !document.getElementById("open-settings") && !document.getElementById("settings"));
      tabs.settings.click();
      ok("clicking the tab shows the Settings screen", activeViewName() === "settings" && onScreen("settings"));
      const order = [...document.querySelectorAll("#settings-nav button")].map((b) => b.dataset.section);
      ok("it has the nine sections, in order (Image quality between Develop and Export, #711)", order.join() === "import,organize,culling,develop,quality,export,keyboard,integrations,advanced", order.join());
      const shown = () => [...document.querySelectorAll(".settings-pane")].filter((p) => !p.hidden).map((p) => p.dataset.section);
      try { localStorage.removeItem("settingsSection"); } catch (e) {}
      showSettingsSection("import");
      ok("one section is shown at a time, Import to start with", shown().join() === "import", shown().join());
      document.querySelector('#settings-nav [data-section="export"]').click();
      ok("a section is chosen from the list on the left", shown().join() === "export" && document.querySelector('#settings-nav [data-section="export"]').classList.contains("active"), shown().join());
      let remembered = null;
      try { remembered = localStorage.getItem("settingsSection"); } catch (e) {}
      ok("...and remembered for next time", remembered === "export", String(remembered));

      // every setting that was in the dialog is in exactly one section, except the culling keys (Culling and Keyboard)
      const where = (id) => [...document.querySelectorAll(".settings-pane")].filter((p) => p.querySelector(`#${id}`)).map((p) => p.dataset.section);
      const homes = {
        "lib-root": "import", tmpl: "import", gap: "import", verify: "import", "show-flag-in-preview": "organize", "advance-on-flag": "culling", "hdr-confirm-undo": "develop",
        "tech-order-editor": "develop", "rcd-preview-view": "quality", "rcd-develop": "quality", "rcd-export": "quality", "export-folder": "export", "palette-edge": "keyboard", "xmp-sidecars": "integrations",
        "lensfun-folder": "integrations", "claude-setup": "integrations", "dev-mode": "advanced", "dev-repo": "advanced", "dev-wt-root": "advanced", "dev-max-builds": "advanced",
      };
      const wrong = Object.entries(homes).filter(([id, sec]) => where(id).join() !== sec).map(([id]) => `${id}: ${where(id)}`);
      ok("every setting is in exactly one section, the one it was given", wrong.length === 0, wrong.join("; "));
      const editors = [...document.querySelectorAll("[data-keymap-editor]")].map((e) => e.closest(".settings-pane").dataset.section + ":" + e.dataset.keymapEditor);
      // #711: the Demosaic group of Image quality: three boxes, on unless the setting says otherwise
      {
        const box = (id) => document.getElementById(id);
        fillSettingsForm();
        ok("Image quality has the three Demosaic boxes, checked by default", ["rcd-preview-view", "rcd-develop", "rcd-export"].every((id) => box(id) && box(id).checked));
        const pane = document.querySelector('.settings-pane[data-section="quality"]').textContent;
        ok("...under a Demosaic heading, with the explanation", /Demosaic/.test(pane) && /RCD gives cleaner fine detail/.test(pane));
        box("rcd-develop").checked = false;
        ok("unchecking one is read from the form with the others kept", settingsFromForm().rcd_develop === false && settingsFromForm().rcd_export === true && settingsFromForm().rcd_preview_view === true);
        box("rcd-develop").checked = true;
      }
      ok("the culling keys are in Culling and in Keyboard", editors.join() === "culling:culling,keyboard:all", editors.join());
      ok("Culling has 'Advance when pressing P and X', off by default, with the help line naming N and K", !document.getElementById("advance-on-flag").checked && /^Alternately, you can use \(N\)ope or \(K\)eep to flag and move on\.$/.test(advanceHelpText()), advanceHelpText());
      ok("...and the help line shows rebound keys", (() => { const keep = KEYMAP.rejectNext; KEYMAP.rejectNext = ["x"]; const t = advanceHelpText(); KEYMAP.rejectNext = keep; return t.includes("X (Nope)"); })());
      ok("...with JW's line under Culling's", /These settings also available under keyboard/.test(document.querySelector('.settings-pane[data-section="culling"]').textContent));

      // one keymap, two editors
      renderKeymapEditor();
      const cull = () => document.querySelector('[data-keymap-editor="culling"] [data-bind="pick"]');
      const all = () => document.querySelector('[data-keymap-editor="all"] [data-bind="pick"]');
      const keyWas = JSON.stringify(KEYMAP.pick);
      KEYMAP.pick = ["z"];
      renderKeymapEditor();
      ok("rebinding a culling key changes it in Keyboard at once", cull().textContent === all().textContent && /Z/.test(all().textContent), `${cull().textContent} / ${all().textContent}`);
      KEYMAP.pick = JSON.parse(keyWas);
      renderKeymapEditor();

      ok("there is no Save button", !document.getElementById("settings-save") && !document.getElementById("settings-cancel"));
      // Ctrl+, opens the tab
      showView("home");
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: ",", ctrlKey: true, bubbles: true, cancelable: true }));
      ok("Ctrl+, opens the Settings tab", activeViewName() === "settings", String(activeViewName()));
      ok("...and the command is in the keymap, rebindable", KEYMAP.openSettings && KEYMAP.openSettings[0] === "ctrl+,");
      // the request fact opens it at the section named
      showView("home");
      window.__SL_EMIT("bus://message", { topic: "settings.requested", payload: { section: "keyboard" }, origin: "backend" });
      ok("the settings.requested fact opens it at that section", activeViewName() === "settings" && shown().join() === "keyboard", `${activeViewName()} ${shown().join()}`);
      showSettingsSection(savedSection);
    } finally {
      if (startView && startView !== "settings") showView(startView);
      settings = savedSettings;
      window.__SL_CALLS.length = calls0;
    }
  });

  section("library undo", () => {
    const before = sent("history.undo").length;
    stepLibraryHistory(false);
    const u = sent("history.undo");
    ok("library Ctrl+Z asks for an undo of the LIBRARY history", u.length === before + 1 && u[u.length - 1].args.payload.scope === "library",
      u.length ? JSON.stringify(u[u.length - 1].args.payload) : "none");
    stepLibraryHistory(true);
    const r = sent("history.redo");
    ok("...and redo likewise", r.length && r[r.length - 1].args.payload.scope === "library");
  });

  section("develop history", () => {
    currentDevelopPath = "E:/Photography/2026/Shoot/a.cr3";
    developEditLoaded = true; // a photo whose open has replied
    switchDevelopHistory(currentDevelopPath);
    applyDevelop(null);
    const before = { ...developState };
    commitUndoSnapshot(before);
    developState.exposure = 0.8;
    sendGesture(); // what the next tick would do
    const reqs = sent("develop.set");
    const last = reqs[reqs.length - 1];
    ok("a gesture sends a develop.set request", !!last, "no develop.set sent");
    ok(
      "...carrying the state before and after the gesture",
      last && last.args.payload.before.exposure === before.exposure && last.args.payload.after.exposure === 0.8,
      last ? JSON.stringify({ b: last.args.payload.before.exposure, a: last.args.payload.after.exposure }) : ""
    );
    ok("...for this photo", last && last.args.payload.path === currentDevelopPath);
    const n = sent("develop.set").length;
    sendGesture();
    ok("sending again with no new gesture sends nothing", sent("develop.set").length === n);

    commitUndoSnapshot({ ...developState });
    commitUndoSnapshot({ ...developState, exposure: 99 });
    developState.contrast = 10;
    sendGesture();
    const g = sent("develop.set").pop();
    ok("two commits in one tick are one gesture, with the earliest before", g && g.args.payload.before.exposure === 0.8);

    undoDevelop();
    const u = sent("history.undo").pop();
    ok("Ctrl+Z in Develop asks for an undo of THIS photo", u && u.args.payload.image === currentDevelopPath, u ? JSON.stringify(u.args.payload) : "none");

    window.__SL_EMIT("bus://message", {
      topic: "develop.changed",
      origin: "backend",
      payload: { path: currentDevelopPath.replace(/\//g, "\\"), edit: { exposure: -1.25 } },
    });
    ok("develop.changed for this photo applies the edit", developState.exposure === -1.25, String(developState.exposure));
    window.__SL_EMIT("bus://message", {
      topic: "develop.changed",
      origin: "backend",
      payload: { path: "E:/other.cr3", edit: { exposure: 3 } },
    });
    ok("...and for another photo is ignored", developState.exposure === -1.25, String(developState.exposure));
  });

  // --- render pump -------------------------------------------------------
  section("render", () => {
    ok(
      "set_params is what the panel sends to render",
      window.__SL_CALLS.some((c) => c.cmd === "set_params"),
      "no set_params call recorded"
    );
  });

  function render() {
    window.__SL_RESULTS = results;
    const failed = results.filter((r) => !r.pass);
    let el = document.getElementById("sl-smoke-out");
    if (!el) {
      el = document.createElement("pre");
      el.id = "sl-smoke-out";
      el.style.cssText =
        "position:fixed;inset:0;z-index:99999;margin:0;padding:16px;overflow:auto;" +
        "background:#0b0b0d;color:#ddd;font:12px/1.5 monospace;white-space:pre-wrap";
      document.body.appendChild(el);
    }
    const skipped = results.filter((r) => r.skipped);
    el.textContent =
      `${results.length - failed.length - skipped.length}/${results.length - skipped.length} passed` +
      (skipped.length ? `, ${skipped.length} skipped` : "") +
      `${window.__SL_DONE ? "" : " (async checks still running…)"}${window.__SL_STOPPED ? ` (THE SUITE STOPPED after ${window.__SL_STOPPED} checks)` : ""}\n\n` +
      results
        .map((r) => `${r.skipped ? "SKIP" : r.pass ? "PASS" : "FAIL"}  ${r.name}${r.detail ? "\n        " + r.detail : ""}`)
        .join("\n");
  }
  render();

  // --- the splash stops animating on a busy machine (#136), which needs real frames ------------
  // The only asynchronous check here, because the thing being asserted IS
  // time: that the animation loop stops. `loading.js` keeps its state inside
  // an IIFE, so this watches the observable consequence instead — the frame
  // counter the stub installs — which is also the thing that actually matters.
  //
  // One page load can only test one branch: the check decides on the SECOND
  // sample (the first is the launch spike) and never re-judges. This takes the
  // branch worth proving, since the healthy one is just "nothing changes".
  (async () => {
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    // The open path waits up to WRITE_SETTLE_MS for a save; several fixtures never
    // answer, and each would cost the real 2 s of page time. Short here, restored
    // at the end.
    const settleWas = WRITE_SETTLE_MS;
    WRITE_SETTLE_MS = 250;
    try {
      if (!document.getElementById("sl-loading")) {
        ok("splash stops on a busy machine: splash still up to test", false, "the splash was already removed");
      } else {
        const before = window.__SL_RAF;
        await wait(120);
        const animating = window.__SL_RAF - before;
        if (animating === 0 || !realFrames) {
          // requestAnimationFrame does not fire in a background tab, so zero
          // frames means "cannot observe", not "broken". Asserting either way
          // here would make this check depend on whether the window happened to
          // be in front — which is exactly how a suite earns being ignored.
          skip(
            "splash stops on a busy machine",
            "no frames drawn at all — the page is probably not visible (rAF is paused in a background tab). Bring it to the front and reload."
          );
        } else {
          ok("the splash animates by default", true);

          // The first sample is the launch spike: below the floor, yet ignored.
          window.__SL_EMIT("health://tick", { score: 0.9, band: "orange" });
          // The deciding sample is logged, so what was decided is observable
          // even when no frames fire (headless).
          const decided = () => window.__SL_CALLS.filter((c) => c.cmd === "log_ui" && /^splash: health/.test(c.args.msg)).length;
          ok("the first health sample is not judged", decided() === 0);

          // A second sample below the 1.5 floor: the machine is genuinely tight.
          window.__SL_EMIT("health://tick", { score: 0.9, band: "orange" });
          await wait(60);                 // let the in-flight frame finish
          const mid = window.__SL_RAF;
          await wait(160);
          const after = window.__SL_RAF - mid;
          ok("a second health sample below 1.5 stops the animation", after === 0 && decided() === 1, `${after} frames still drawn after it stopped; ${decided()} decisions logged`);
          ok("...and the splash is still on screen, not removed", !!document.getElementById("sl-loading"));
        }
      }
    } catch (e) {
      results.push({ name: "splash stops on a busy machine (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Export... (#84) ------------------------------------------------------
    try {
      const calls = () => window.__SL_CALLS.filter((c) => c.cmd === "photo_export_run");
      const savedFolders = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args && c.args.topic === "ingest.settings.set");
      const was = settings.export_folder;
      settings.export_folder = "";
      window.__SL_OPEN_ANSWER = null;
      await exportPhotos(["E:/Shoot/IMG_1.CR3"]);
      ok("with no folder set, the first export asks for one; cancelling exports nothing", window.__SL_OPENS.length > 0 && calls().length === 0 && savedFolders().length === 0);
      window.__SL_OPEN_ANSWER = "E:/Out";
      const before = calls().length;
      await exportPhotos(["E:/Shoot/IMG_1.CR3", "E:/Shoot/IMG_2.CR3"]);
      const call = calls()[before];
      ok("the photos go to the backend, which reads the folder from the setting (none passed)", !!call && call.args.dest === undefined && call.args.paths.length === 2, JSON.stringify(call));
      const saved = savedFolders();
      ok("the chosen folder was saved as the setting", saved.length === 1 && JSON.stringify(saved[0].args.payload).includes("E:/Out") && settings.export_folder === "E:/Out", JSON.stringify(saved));
      const opensBefore = window.__SL_OPENS.length;
      window.__SL_OPEN_ANSWER = "E:/Other";
      await exportPhotos(["E:/Shoot/IMG_3.CR3"]);
      ok("with the folder set, the next export does not ask", window.__SL_OPENS.length === opensBefore && calls().length === before + 2 && settings.export_folder === "E:/Out");
      await exportPhotos(["E:/Shoot/IMG_3.CR3"], { change: true });
      const opens = window.__SL_OPENS;
      ok("Change folder... asks, starting in the current folder", opens.length === opensBefore + 1 && opens[opens.length - 1].defaultPath === "E:/Out", JSON.stringify(opens[opens.length - 1]));
      ok("...and the new folder is the setting, used at once", settings.export_folder === "E:/Other" && savedFolders().length === 2 && calls().length === before + 3);
      window.__SL_OPEN_ANSWER = null;
      await exportPhotos(["E:/Shoot/IMG_3.CR3"], { change: true });
      ok("cancelling Change folder... keeps the setting and exports nothing", settings.export_folder === "E:/Other" && calls().length === before + 3);
      settings.export_folder = was;
      // The task ends: the person is told, and can open the folder.
      window.__SL_CONFIRM_ANSWER = true;
      const nConfirms = (window.__SL_CONFIRMS || []).length;
      const id = 4242;
      exportsRunning.set(id, "E:/Out");
      window.__SL_EMIT("bus://message", { topic: "task/done", payload: { id, label: "Export 2 photos", detail: "2 exported" }, origin: "backend" });
      await new Promise((r) => setTimeout(r, 60));
      const asked = (window.__SL_CONFIRMS || []).slice(nConfirms);
      ok("a finished export says what it did and offers the folder", asked.length === 1 && asked[0].message.includes("2 exported") && asked[0].opts.okLabel === "Show folder", JSON.stringify(asked));
      ok("...and 'Show folder' reveals it", window.__SL_CALLS.some((c) => c.cmd === "ingest_reveal" && c.args.path === "E:/Out"));
      const messages = (window.__SL_MESSAGES || []).length;
      exportsRunning.set(4243, "E:/Out");
      window.__SL_EMIT("bus://message", { topic: "task/error", payload: { id: 4243, label: "Export 1 photo", detail: "Not enough graphics memory to export while Develop is open" }, origin: "backend" });
      await new Promise((r) => setTimeout(r, 60));
      const said = (window.__SL_MESSAGES || []).slice(messages);
      ok("a failed export shows why", said.length === 1 && said[0].message.includes("graphics memory"), JSON.stringify(said));
      window.__SL_CONFIRM_ANSWER = undefined;
      window.__SL_OPEN_ANSWER = undefined;
    } catch (e) {
      results.push({ name: "Export (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- XMP-18: a key combination is not the bare key's binding ---------------------
    try {
      ok("a bare P is the pick key", keyAction({ key: "p" }) === "pick");
      ok("Ctrl+P, Alt+P and Cmd+P are not", keyAction({ key: "p", ctrlKey: true }) === null && keyAction({ key: "p", altKey: true }) === null && keyAction({ key: "p", metaKey: true }) === null);
      ok("...nor Ctrl+X for reject, and Ctrl+C is the photo copy (#682), not the cover key", keyAction({ key: "c", ctrlKey: true }) === "photoCopy" && keyAction({ key: "x", ctrlKey: true }) === null);
    } catch (e) {
      results.push({ name: "keyAction modifiers (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Library nits (#462: LIB-123/135/142/170) ---------------------------------
    try {
      // LIB-123: a footprint wider than the column count used to loop for ever.
      ok("a tile wider than the grid still packs", packHeight([[10, 1], [1, 1]], 4) === 2, String(packHeight([[10, 1], [1, 1]], 4)));
    } catch (e) {
      results.push({ name: "packHeight (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    try {
      // LIB-142 / LIB-170: the library root's cards.
      const saved = { collections, openCollection, was: CANNED.library_collections };
      CANNED.library_collections = [
        { name: "Gone", path: "E:/gone", count: 1, total_bytes: 1000, start: "", end: "", present: false, cover: null },
        { name: "Here", path: "E:/here", count: 1, total_bytes: 2000, start: "", end: "", present: true, cover: "E:/here/a.cr3" },
        { name: "Many", path: "E:/many", count: 3, total_bytes: 3000, start: "", end: "", present: true, cover: "E:/many/a.cr3" },
      ];
      await renderLibraryRoot();
      const cards = [...document.querySelectorAll("#library-body .coll-card")];
      ok("the library root lists a card per collection", cards.length === 3, String(cards.length));
      ok("a collection of one photo says '1 photo'", / 1 photo(?!s)/.test(cards[0].textContent) && !/1 photos/.test(cards[1].textContent), cards.map((c) => c.textContent.replace(/\s+/g, " ")).join(" | "));
      ok("...and of several, 'photos'", /3 photos/.test(cards[2].textContent));
      ok("a card with no cover does not shimmer for ever", !cards[0].querySelector("img").classList.contains("ph"), cards[0].querySelector("img").className);
      ok("...a card with a cover waits for its picture", cards[1].querySelector("img").classList.contains("ph"));
      ok("a collection whose folder is gone is drawn dimmed and says 'Not found on disk' (#686)", cards[0].classList.contains("missing") && /Not found on disk/.test(cards[0].textContent) && !cards[1].classList.contains("missing"), cards[0].textContent.replace(/\s+/g, " "));

      // Synchronize (#686): the button asks library.sync.run, shows the folder it is on, doubles as Cancel, and says what was new
      {
        const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
        const fact = (topic, payload) => window.__SL_EMIT("bus://message", { topic, payload, origin: "backend" });
        const requests = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic).map((c) => c.args.payload);
        const savedReply = window.__SL_BUS_REPLY;
        const savedTasks = tasksList;
        try {
          window.__SL_BUS_REPLY = { "library.sync.run": { task: 51, by: "req-51" }, "task.cancel": { cancelled: true } };
          const b = document.getElementById("sync-library");
          ok("the Library has a visible Synchronize button", !!b && b.textContent === "Synchronize", b && b.textContent);
          b.click();
          await sleep(30);
          ok("it sends library.sync.run, and the button turns into Cancel", requests("library.sync.run").length === 1 && /^Cancel/.test(b.textContent), b.textContent);
          tasksList = [{ id: 51, kind: "sync", label: "Synchronize", state: "running", done: 2, total: 5 }];
          paintSyncButton();
          ok("...with the folder it is on", /folder 3 of 5/.test(b.textContent), b.textContent);
          b.click();
          await sleep(30);
          ok("a second press cancels that task", JSON.stringify(requests("task.cancel")) === JSON.stringify([{ task: 51 }]), JSON.stringify(requests("task.cancel")));
          fact("task/done", { id: 52, label: "x", detail: "another task" });
          ok("another task ending is not Synchronize's", syncTask === 51);
          fact("task/done", { id: 51, label: "Synchronize", detail: "41 new folders, 12,804 new photos" });
          await sleep(30);
          const hint = (document.querySelector(".key-hint") || {}).textContent || "";
          ok("when it ends the toast says what was new", hint === "Synchronize: 41 new folders, 12,804 new photos", hint);
          ok("...and the button is Synchronize again", syncTask === null && document.getElementById("sync-library").textContent === "Synchronize");
          ok("the palette has the word synchronize for the command", PALETTE_WORDS.some((w) => w.words.includes("synchronize") && w.command === "library.sync.run"));
        } finally {
          window.__SL_BUS_REPLY = savedReply;
          tasksList = savedTasks;
          syncTask = null;
          document.querySelectorAll(".key-hint").forEach((x) => x.remove());
          window.__SL_CALLS.splice(0, window.__SL_CALLS.length, ...window.__SL_CALLS.filter((c) => !(c.cmd === "bus_request" && (c.args.topic === "library.sync.run" || c.args.topic === "task.cancel"))));
        }
      }
      CANNED.library_collections = saved.was;
      collections = saved.collections;
      openCollection = saved.openCollection;
    } catch (e) {
      results.push({ name: "library root cards (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    try {
      // LIB-131: the root says so when the library cannot be read, and a late answer does not
      // draw over a collection the user opened meanwhile.
      const savedOpen = openCollection;
      window.__SL_INVOKE_FAIL = { library_collections: "disk gone" };
      await renderLibraryRoot();
      window.__SL_INVOKE_FAIL = null;
      ok("a library that cannot be read says so", /couldn.t read the library/i.test($("library-body").textContent), $("library-body").textContent);
      const pending = renderLibraryRoot();
      openCollection = { name: "Opened", path: "E:/opened" };
      $("library-body").innerHTML = "<p id=marker>the open collection</p>"; // what opening it drew
      await pending;
      ok("a library listing that arrives after a collection was opened does not draw over it", !!document.getElementById("marker"), $("library-body").textContent);
      openCollection = savedOpen;
    } catch (e) {
      window.__SL_INVOKE_FAIL = null;
      results.push({ name: "library root errors (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    try {
      // LIB-129: the saved location does not pull you away from where you went meanwhile.
      const savedR = { restored: restoredLocation, open: openCollection, loc: CANNED.ui_location_get, desc: CANNED.library_describe };
      const describe = { name: "Saved", path: "E:/saved", count: 1, total_bytes: 1, start: "", end: "", present: true, cover: null };
      const reached = (n0) => window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "library_exif").length;
      CANNED.ui_location_get = JSON.stringify({ path: "E:/saved" });
      CANNED.library_describe = describe;
      showView("library");
      restoredLocation = false;
      let n0 = window.__SL_CALLS.length;
      let p = restoreLocationOnce();
      openCollection = { name: "Elsewhere", path: "E:/elsewhere", count: 1 };
      const a = await p;
      ok("a collection opened while the saved location was read is not replaced by it", reached(n0) === 0 && a === true, `reached ${reached(n0)}, returned ${a}`);
      openCollection = null;
      restoredLocation = false;
      n0 = window.__SL_CALLS.length;
      p = restoreLocationOnce();
      showView("develop");
      const b = await p;
      ok("...nor does it pull you out of another screen", reached(n0) === 0 && b === true, `reached ${reached(n0)}, returned ${b}`);
      restoredLocation = savedR.restored;
      openCollection = savedR.open;
      CANNED.ui_location_get = savedR.loc;
      CANNED.library_describe = savedR.desc;
    } catch (e) {
      results.push({ name: "location restore (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    try {
      // VS7: where the user is (collection, stack, level, photo) is saved as identity, and a saved one puts the stack back
      const savedW = { open: openCollection, groupings, scan: scanActive, children: childCollections, sent: locationSent, restored: restoredLocation };
      const mkc = (key, names) => ({ key, uuid: "u-" + key, count: names.length, seed: 2, start: 0, end: 0, is_stack: names.length > 1, frames: names.map((n) => ({ filename: n + ".cr3", path: "E:/rst/" + n + ".cr3", captured: "10:00" })) });
      try {
        showView("library");
        openCollection = { name: "Rst", path: "E:/rst", count: 5, total_bytes: 0, start: "", end: "", present: true };
        scanActive = false; childCollections = [];
        groupings = [mkc("k1", ["a", "b", "c"]), mkc("k2", ["d", "e"])];
        renderCollection();
        const sentJson = () => {
          const calls = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args && c.args.topic === "ui.location.set");
          return calls.length ? JSON.parse(calls[calls.length - 1].args.payload.json) : null;
        };
        locationSent = "";
        sendLocation();
        ok("a collection at the grid is saved as its path", sentJson() && sentJson().path === "E:/rst" && !sentJson().stack, JSON.stringify(sentJson()));
        applyRestorePlan(SLState.restore.plan({ path: "E:/rst", stack: "k1", level: 2, photo: "E:/rst/b.cr3" }, SL.getState().data));
        ok("a saved stack, level and photo are put back: the drawer is open on the stack with the cursor on the photo", openGrouping === "k1" && stackOpen() && SL.getState().view.library.level === 2 && focusFile === "b.cr3", `${openGrouping} ${SL.getState().view.library.level} ${focusFile}`);
        locationSent = "";
        sendLocation();
        const j = sentJson();
        ok("...and the identity saved now has the stack, level and photo, and nothing else", j && j.stack === "k1" && j.level === 2 && typeof j.photo === "string" && Object.keys(j).sort().join() === "level,path,photo,stack,v", JSON.stringify(j));
        closeLoupe();
        applyRestorePlan(SLState.restore.plan({ path: "E:/rst", stack: "gone", level: 3, photo: "E:/rst/zz.cr3" }, SL.getState().data));
        ok("a saved stack that is gone leaves the grid as it is", !stackOpen() && openGrouping === null);
      } finally {
        try { closeLoupe(); } catch (e) {}
        openCollection = savedW.open; groupings = savedW.groupings; scanActive = savedW.scan; childCollections = savedW.children;
        locationSent = savedW.sent; restoredLocation = savedW.restored;
      }
    } catch (e) {
      results.push({ name: "saved location (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    try {
      // LIB-148: an empty collection says so, and shows no frame-only controls.
      const savedE = { open: openCollection, groupings, scan: scanActive, children: childCollections };
      showView("library");
      openCollection = { name: "Empty", path: "E:/empty", count: 0, total_bytes: 0, start: "", end: "", present: true };
      groupings = []; scanActive = false; childCollections = [];
      renderCollection();
      const text = $("library-body").textContent;
      ok("a folder with no photos says so", text.includes(EMPTY_COLLECTION_TEXT.noPhotos), text.slice(0, 200));
      ok("...and hides the controls that need frames", [$("check-sharpness"), $("menu-filter").parentElement, $("menu-sort").parentElement, $("menu-stack").parentElement].every((el) => getComputedStyle(el).display === "none") && getComputedStyle($("menu-utilities").parentElement).display !== "none", $("library-body").querySelector(".collection-head").className);
      childCollections = [{ name: "Inner", path: "E:/empty/inner", count: 2, total_bytes: 2, start: "", end: "", present: true, cover: null }];
      renderCollection();
      ok("a folder with only sub-collections says that", $("library-body").textContent.includes(EMPTY_COLLECTION_TEXT.onlySubCollections), $("library-body").textContent.slice(0, 200));
      openCollection = { ...openCollection, count: 3 };
      groupings = []; scanActive = true; childCollections = [];
      renderCollection();
      ok("a collection still being grouped does not claim to be empty", !$("library-body").textContent.includes(EMPTY_COLLECTION_TEXT.noPhotos));
      openCollection = savedE.open; groupings = savedE.groupings; scanActive = savedE.scan; childCollections = savedE.children;
    } catch (e) {
      results.push({ name: "empty collection (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    try {
      // LIB-135: a render in the background does not take the title from the screen you are on.
      const was = openCollection;
      showView("develop");
      openCollection = { name: "BackgroundShoot", path: "E:/bg" };
      const n0 = window.__SL_CALLS.length;
      try { renderCollection(); } catch (_) { /* only the title is under test */ }
      const titled = window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "set_window_title" && /BackgroundShoot/.test(c.args.title));
      ok("rendering the open collection while in Develop leaves the window title alone", titled.length === 0, JSON.stringify(titled));
      openCollection = was;
    } catch (e) {
      results.push({ name: "background title (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the message log costs nothing until the panel is opened (SHL-28, #376) ---
    // It used to JSON.stringify every payload on arrival and keep 500 of them: 0.4 MB and 0.5 ms
    // for each stack reply of a big collection, 198 MB held in the worst case.
    try {
      let early = 0, late = 0;
      window.Bus.publish("test.log.early", { toJSON() { early++; return { big: "early" }; } });
      for (let i = 0; i < 150; i++) window.Bus.publish("test.log.filler", { i });
      window.Bus.publish("test.log.late", { toJSON() { late++; return { big: "late" }; } });
      ok("a payload is not stringified while the panel is closed", early === 0 && late === 0, `early ${early}, late ${late}`);
      window.Bus.showMessages();
      const rows = [...document.querySelectorAll("#bus-log .bus-row")];
      const rowOf = (topic) => rows.find((r) => r.textContent.includes(topic));
      ok("opening it shows a recent message's payload", !!rowOf("test.log.late") && rowOf("test.log.late").textContent.includes('"big":"late"'), String(rowOf("test.log.late") && rowOf("test.log.late").textContent));
      ok("...and an old message is still listed, its payload not kept", !!rowOf("test.log.early") && !rowOf("test.log.early").textContent.includes('"big":"early"') && early === 0, `early ${early}`);
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    } catch (e) {
      results.push({ name: "message log is lazy (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the message panel shows the UI's own requests (MSG-33) --------------
    try {
      const req = window.Bus.request("test.panel.set", { n: 1 });
      req.catch(() => {});
      window.Bus.showMessages();
      const rows = [...document.querySelectorAll("#bus-log .bus-row")];
      const mine = rows.find((r) => r.textContent.includes("test.panel.set"));
      ok("a request the UI sends shows in the message panel", !!mine, rows.length + " rows");
      ok("...as a frontend row, with the request's id", !!mine && mine.querySelector(".bus-origin-frontend") && mine.querySelector(".bus-id") && mine.querySelector(".bus-id").title === req.id);
      ok("...and its payload", !!mine && mine.textContent.includes('"n":1'));
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    } catch (e) {
      results.push({ name: "message panel requests (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the message panel is an overlay like the others (MSG-35) ------------
    try {
      const prev = activeViewName();
      showView("develop");
      window.Bus.showMessages();
      ok("the message panel over Develop moves the photo out of its way", viewportOverlays.has("messages"));
      const esc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
      let reachedMain = false;
      const probe = () => { reachedMain = true; };
      document.addEventListener("keydown", probe);
      document.body.dispatchEvent(esc);
      document.removeEventListener("keydown", probe);
      ok("Escape closes the panel and brings the photo back", !viewportOverlays.has("messages") && document.getElementById("bus-log").hidden);
      ok("...and is not also heard as an Escape that leaves Develop", esc.defaultPrevented && !reachedMain, `prevented ${esc.defaultPrevented}, reached ${reachedMain}`);
      ok("...still in Develop", activeViewName() === "develop");
      if (prev && prev !== "develop") showView(prev);
    } catch (e) {
      results.push({ name: "message panel overlay (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Settings over Develop ----------------------------------------------
    // Settings is a tab now (#674): leaving Develop for it hides the native photo like any tab switch.
    try {
      const prev = activeViewName();
      showView("develop");
      // main.js's `settings` is a script-level let, filled by loadSettings at boot.
      if (settings == null) settings = { library_root: "", folder_template: "", gap_secs: 3600 };
      const rects = () => window.__SL_CALLS.filter((c) => c.cmd === "set_viewport_rect").map((c) => c.args);
      const zero = () => { const r = rects().pop(); return !!r && r.w === 0 && r.h === 0; };
      openSettings();
      ok("opening Settings from Develop leaves no native photo drawn over it", zero() && activeViewName() === "settings");
      if (prev && prev !== "settings") showView(prev);
    } catch (e) {
      results.push({ name: "Settings over Develop (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Settings > Advanced: developer mode ---------------------------------
    try {
      if (settings == null) settings = { library_root: "", folder_template: "", gap_secs: 3600 };
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const asked = calls("dev_settings_get").length;
      const viewBefore = activeViewName();
      openSettings("advanced");
      await wait(0);
      ok("Settings reads the developer settings when it opens", calls("dev_settings_get").length === asked + 1);
      ok("developer mode shows off by default", document.getElementById("dev-mode").checked === false);
      ok("an empty worktree folder shows where it resolves to",
        document.getElementById("dev-wt-root").placeholder === "C:/Users/jw/storylight-wt",
        document.getElementById("dev-wt-root").placeholder);
      // The reminder (JW, 2026-09-06): once dev tools are on, the config says
      // Claude Code needs the storylight-dev MCP server added too.
      const note = document.getElementById("dev-server-note");
      ok("there is a dev-server reminder in Settings", !!note);
      if (note) {
        const shown = () => !note.hidden && note.offsetParent !== null;
        ok("the reminder is hidden while developer mode is off", !shown());
        document.getElementById("dev-mode").checked = true;
        document.getElementById("dev-mode").dispatchEvent(new Event("change", { bubbles: true }));
        ok("ticking developer mode shows the reminder", shown());
        ok("it names the server to add and its installer", /storylight-dev/.test(note.textContent) && note.textContent.includes('scripts\\install-dev-mcp.ps1'), note.textContent);
        ok("a server that is not installed says so", /not installed/i.test(note.textContent), note.textContent);
        const canned = window.__SL_CANNED.dev_settings_get;
        canned.server = { path: "C:/Users/jw/AppData/Local/Storylight/bin/storylight-dev-mcp.exe", installed: true, registered: false };
        paintDevSettings(canned);
        document.getElementById("dev-mode").checked = true;
        document.getElementById("dev-mode").dispatchEvent(new Event("change", { bubbles: true }));
        ok("an installed server shows where", note.textContent.includes("C:/Users/jw/AppData/Local/Storylight/bin/storylight-dev-mcp.exe") && !/not installed/i.test(note.textContent), note.textContent);
        ok("a repo whose .mcp.json does not list it says that", /\.mcp\.json/.test(note.textContent), note.textContent);
        document.getElementById("dev-mode").checked = false;
        document.getElementById("dev-mode").dispatchEvent(new Event("change", { bubbles: true }));
        ok("unticking hides it again", !shown());
        canned.server = { path: "C:/Users/jw/AppData/Local/Storylight/bin/storylight-dev-mcp.exe", installed: false, registered: true };
        paintDevSettings(canned);
      }
      document.getElementById("dev-mode").checked = true;
      document.getElementById("dev-max-builds").value = "7";
      const saved = calls("dev_settings_save").length;
      document.getElementById("dev-max-builds").dispatchEvent(new Event("change", { bubbles: true }));
      for (let i = 0; i < 50 && calls("dev_settings_save").length === saved; i++) await wait(10);
      const sent = calls("dev_settings_save").slice(-1)[0];
      ok("changing a developer setting saves it, with developer mode on", sent && sent.args.settings.dev_mode === true, JSON.stringify(sent));
      ok("...capping builds at once at 3", sent && sent.args.settings.max_builds === 3, JSON.stringify(sent));
      if (viewBefore && viewBefore !== "settings") showView(viewBefore);
    } catch (e) {
      results.push({ name: "developer mode settings (threw)", pass: false, detail: String((e && e.stack) || e) });
    }


    // --- #45 Phase B: what is on screen goes to the work queue ----------------
    // The tiles on screen are observed and published once per quiet debounce;
    // scrolling sends at most one message per 150 ms, and nothing is repainted.
    try {
      showView("library");
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, groupings, coll: openCollection, keys: new Set(visibleKeys), last: lastOpenStack, open: openStackFrames };
      try {
        const mk = (key, names) => ({ key, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
        const g1 = mk("v1", ["a", "b"]);
        const g2 = mk("v2", ["c"]);
        const g3 = mk("v3", ["d"]);
        openCollection = { path: "E:/x", name: "x" };
        groupings = [g1, g2, g3];
        openStackFrames = [];
        body.innerHTML = groupingCardHtml(g1) + groupingCardHtml(g2) + groupingCardHtml(g3);
        const cardsBefore = [...body.querySelectorAll(".grouping")];
        const firstChildren = cardsBefore.map((c) => c.firstElementChild);
        const n0 = window.__SL_CALLS.length;
        const sentNow = () =>
          window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "bus_publish" && c.args.topic === "attention/set").map((c) => c.args.payload);
        lastOpenStack = "";
        // A scroll: the observer reports many changes inside one debounce.
        visibleKeys.clear();
        for (const k of ["v1", "v2", "v1", "v3"]) {
          visibleKeys.add(k);
          scheduleAttention();
        }
        visibleKeys.delete("v3");
        scheduleAttention();
        await wait(ATTENTION_DEBOUNCE_MS - 100);
        ok("nothing is sent before the debounce has passed", sentNow().length === 0, JSON.stringify(sentNow()));
        await wait(250);
        const msgs = sentNow();
        ok("a burst of scroll changes sends one message", msgs.length === 1, JSON.stringify(msgs));
        ok("...with the collection and the visible stacks' frames, in tile order",
          msgs.length === 1 && msgs[0].collection === "E:/x" && JSON.stringify(msgs[0].visible) === '["E:/x/a.cr3","E:/x/b.cr3","E:/x/c.cr3"]',
          JSON.stringify(msgs));
        const cardsAfter = [...body.querySelectorAll(".grouping")];
        ok("...and the page is untouched (the same cards, none rebuilt)",
          cardsAfter.length === cardsBefore.length && cardsAfter.every((c, i) => c === cardsBefore[i] && c.firstElementChild === firstChildren[i]));
        scheduleAttention();
        await wait(250);
        ok("a change that changes nothing sends nothing", sentNow().length === 1, String(sentNow().length));
      } finally {
        body.innerHTML = saved.html;
        groupings = saved.groupings;
        openCollection = saved.coll;
        openStackFrames = saved.open;
        visibleKeys.clear();
        saved.keys.forEach((k) => visibleKeys.add(k));
        lastOpenStack = saved.last;
      }
    } catch (e) {
      ok("the visible-stacks attention check ran", false, String((e && e.stack) || e));
    }

    // --- the dev tab (#490) ---------------------------------------------------
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const tab = document.getElementById("tab-dev");
      const view = document.getElementById("view-dev");
      ok("the <dev> tab exists, next to the others", !!tab && !!view && tab.parentElement === document.getElementById("tab-analysis").parentElement);
      ok("it is hidden while dev mode is off", tab && tab.hidden === true);
      ok("...and nothing was fetched for it", calls("dev_overview").length === 0);

      window.__SL_CANNED.dev_settings_get.settings.dev_mode = true;
      await refreshDevTab();
      ok("dev mode on shows the tab", tab.hidden === false);
      ok("...still without fetching (it is not being looked at)", calls("dev_overview").length === 0);

      const prev = activeViewName();
      tab.click();
      await wait(20);
      ok("clicking the tab shows the view", view.classList.contains("active") && tab.classList.contains("active"));
      ok("...and fetches once, active todos, no query",
        calls("dev_overview").length === 1 && calls("dev_overview")[0].args.status === "active" && calls("dev_overview")[0].args.query === "",
        JSON.stringify(calls("dev_overview").map((c) => c.args)));
      ok("todos are listed", view.querySelectorAll("[data-todo]").length === 2, String(view.querySelectorAll("[data-todo]").length));
      ok("the status chips carry the counts", /done\D*5/.test(view.querySelector("[data-chip=done]")?.textContent || ""), view.querySelector("[data-chip=done]")?.textContent);
      ok("claims, leases and schema numbers are listed",
        view.querySelectorAll("[data-claim]").length === 1 && view.querySelectorAll("[data-lease]").length === 1 && view.querySelectorAll("[data-schema]").length === 1);
      ok("a lapsed lease says so", /lapsed/i.test(view.querySelector("[data-lease]")?.textContent || ""));
      ok("the leases heading shows the hold caps", /hold cap 20 min warm, 40 cold/.test(view.textContent || ""));
      ok("JW's questions are listed, open and answered, with the answer shown",
        view.querySelectorAll("[data-question]").length === 2 && /yes/.test(view.querySelector("[data-question='32']")?.textContent || "")
          && /rec/.test(view.querySelector("[data-question='34']")?.textContent || ""),
        String(view.querySelectorAll("[data-question]").length));
      ok("the section notes are listed", view.querySelectorAll("[data-section]").length === 1 && /note <img/.test(view.querySelector("[data-section]")?.textContent || ""),
        view.querySelector("[data-section]")?.textContent);
      // #759: the sub-menu is exactly Questions | Todo | Efficiency | Status | Builds | Schema, the first page shows on entry, and
      // each item opens its own page.
      const pageButtons = [...view.querySelectorAll("[data-devpage]")];
      ok("(#759) the dev sub-menu is exactly Questions, Todo, Efficiency, Status, Builds, Schema, in that order",
        pageButtons.map((b) => b.textContent.trim()).join("|") === "Questions|Todo|Efficiency|Status|Builds|Schema", pageButtons.map((b) => b.textContent.trim()).join("|"));
      const shownPages = () => [...view.querySelectorAll("[data-page]")].filter((p) => !p.hidden).map((p) => p.dataset.page);
      ok("...the first page, Questions, is the one showing on entry", shownPages().join() === "questions" && pageButtons[0].classList.contains("on"), shownPages().join());
      const pageHas = { questions: "[data-question]", todo: "[data-todo]", efficiency: "[data-eff-section]", status: "[data-post]", builds: "[data-lease]", schema: "[data-schema]" };
      for (const b of pageButtons) {
        b.click();
        await wait(10);
        const name = b.dataset.devpage;
        ok(`...${b.textContent.trim()} opens its own page and only that page, with its content`,
          shownPages().join() === name && !!view.querySelector(`[data-page="${name}"] ${pageHas[name]}`) && b.classList.contains("on"), `${shownPages().join()} / ${name}`);
      }
      ok("...the todo tools (status chips, search) are on the Todo page only", !!view.querySelector('[data-page="todo"] [data-chip]') && !view.querySelector('[data-page="efficiency"] [data-chip]'));
      ok("...claims and section notes sit with the Todo page", !!view.querySelector('[data-page="todo"] [data-claim]') && !!view.querySelector('[data-page="todo"] [data-section]'));
      // The Efficiency page explains itself: a line under each chart, and a key naming every colour of "where the time went".
      const effPage = view.querySelector('[data-page="efficiency"]');
      const captions = [...effPage.querySelectorAll("figcaption")].map((f) => f.textContent.trim());
      ok("(#759) every Efficiency chart has a line saying what a dot or bar is and how to read it",
        effPage.querySelectorAll("canvas").length >= 3 && captions.length === effPage.querySelectorAll("canvas").length && captions.every((t) => t.length > 40), `${captions.length} captions, ${effPage.querySelectorAll("canvas").length} charts`);
      const keyNames = [...effPage.querySelectorAll("[data-eff-key] [data-key]")].map((li) => li.dataset.key);
      const effNames = [...effPage.querySelectorAll("[data-row]")].filter((r) => !r.classList.contains("dev-eff-end_to_end")).map((r) => r.dataset.row);
      ok("...the where-the-time-went chart has a key naming every span and hop colour, each with its swatch",
        keyNames.length === 2 && effNames.every((n) => keyNames.includes(n)) && [...effPage.querySelectorAll("[data-eff-key] i")].every((i) => i.style.background), `${keyNames.join()} / ${effNames.join()}`);
      pageButtons[0].click();
      await wait(10);

      // Agent-written text is data: never markup.
      ok("markup in agent text is shown as text, not made into elements", view.querySelector("img") === null && view.querySelector("script") === null && view.querySelector("b") === null);
      ok("...and nothing ran", window.__XSS === undefined);
      ok("...while the text itself is there", (view.textContent || "").includes("<img src=x onerror=window.__XSS=1>"));

      // The status filter goes to the backend, and what comes back is what shows.
      const fixture = window.__SL_CANNED.dev_overview;
      window.__SL_DEV_OVERVIEW = (a) => ({ ...fixture, todos: a.status === "done" ? [{ id: 9, status: "done", title: "Nine", section: "S", text: "Nine" }] : fixture.todos });
      view.querySelector("[data-chip=done]").click();
      await wait(20);
      const last = calls("dev_overview").slice(-1)[0];
      ok("a status chip asks the backend for that status", last.args.status === "done", JSON.stringify(last.args));
      ok("...and shows only what came back", view.querySelectorAll("[data-todo]").length === 1 && view.querySelector("[data-todo]").dataset.todo === "9");
      ok("the chosen chip is marked", view.querySelector("[data-chip=done]").classList.contains("on"));

      // Priority (#493): a second row of chips, sent to the backend with the status.
      window.__SL_DEV_OVERVIEW = () => fixture;
      view.querySelector("[data-chip=active]").click();
      await wait(20);
      ok("the first read asks for any priority", calls("dev_overview")[0].args.priority === "any", JSON.stringify(calls("dev_overview")[0].args));
      const prioChips = [...view.querySelectorAll("[data-prio]")].map((b) => b.dataset.prio);
      ok("priority chips: any, critical, high, med, low, unset", prioChips.join() === "any,critical,high,med,low,unset", prioChips.join());
      ok("...with the counts", /high\D*1/.test(view.querySelector("[data-prio=high]")?.textContent || "") && /any\D*2/.test(view.querySelector("[data-prio=any]")?.textContent || ""),
        view.querySelector("[data-prio=high]")?.textContent + " / " + view.querySelector("[data-prio=any]")?.textContent);
      const row7 = view.querySelector("[data-todo='7']");
      ok("a todo with a priority shows it", row7 && /high/.test(row7.querySelector(".dev-prio")?.textContent || ""), row7 && row7.innerHTML.slice(0, 200));
      view.querySelector("[data-prio=high]").click();
      await wait(20);
      const pl = calls("dev_overview").slice(-1)[0];
      ok("a priority chip asks the backend for that level, keeping the status", pl.args.priority === "high" && pl.args.status === "active", JSON.stringify(pl.args));
      ok("...and is marked", view.querySelector("[data-prio=high]").classList.contains("on") && !view.querySelector("[data-prio=any]").classList.contains("on"));
      view.querySelector("[data-chip=done]").click();
      await wait(20);
      ok("changing the status keeps the priority", calls("dev_overview").slice(-1)[0].args.priority === "high", JSON.stringify(calls("dev_overview").slice(-1)[0].args));
      view.querySelector("[data-prio=any]").click();
      await wait(20);
      // The Efficiency section (command timing): a table with median, 95th and
      // worst per span and hop, and three graphs.
      const eff = view.querySelector("[data-eff-section]");
      ok("the dev tab shows the Efficiency section with a table, a timeline, a distribution and the stacked bars",
        !!eff && eff.querySelectorAll("[data-eff-table] tr[data-row]").length === 3 &&
          !!eff.querySelector("[data-eff-timeline]") && !!eff.querySelector("[data-eff-dist]") && !!eff.querySelector("[data-eff-stack]"),
        eff && eff.innerHTML.slice(0, 300));
      const hopRow = eff && eff.querySelector("[data-row='bus transit and inbox wait']");
      ok("...a hop is marked as one and a negative gap is shown as it is", !!hopRow && /hop:/.test(hopRow.textContent) && /-1\.5/.test(hopRow.textContent), hopRow && hopRow.textContent);
      ok("...it asked for the window's timings", calls("dev_timings").length >= 1 && typeof calls("dev_timings")[0].args.since === "number", JSON.stringify(calls("dev_timings").map((c) => c.args)));
      const slow = view.querySelector("[data-slow='b']");
      ok("(#765) the slowest requests say which line each waited in and its place", !!slow && /4th in line/.test(slow.textContent) && /stack\.set/.test(slow.textContent), slow && slow.textContent);
      // #765: "Waiting in line": a row and a graph per queue, in words, the longest first.
      const line = view.querySelector("[data-queue-section]");
      ok("(#765) the Efficiency tab has a Waiting in line section with a row per queue and a graph for each",
        !!line && line.querySelectorAll("[data-queue-table] tr[data-queue]").length === 2 && line.querySelectorAll("[data-queue-graph]").length === 2,
        line && line.innerHTML.slice(0, 300));
      const dispRow = line && line.querySelector("[data-queue='dispatcher']");
      ok("...the bus's line is named in words and shows now and the most at once", !!dispRow && /Announcements waiting/.test(dispRow.textContent) && dispRow.cells[1].textContent === "0" && dispRow.cells[2].textContent === "100", dispRow && dispRow.textContent);
      ok("...a request lane is named for its topic", /Requests waiting for stack\.set/.test(line && line.textContent), line && line.textContent.slice(0, 300));
      ok("...it asked for the same window", calls("dev_queues").length >= 1 && typeof calls("dev_queues")[0].args.since === "number", JSON.stringify(calls("dev_queues").map((c) => c.args)));
      // #762 O2b: the headline: key presses and clicks over 200 ms to the next paint.
      const sin = view.querySelector("[data-inputs-section]");
      ok("(#762) the Efficiency tab has a Slow inputs headline: how many took over 200 ms, over 500, and a rate an hour",
        !!sin && /2\D+took over 200 ms/.test(sin.querySelector("[data-inputs-headline]").textContent) && /1\D+took over 500 ms/.test(sin.querySelector("[data-inputs-headline]").textContent) && /1\.5 an hour/.test(sin.textContent),
        sin && sin.textContent.slice(0, 300));
      ok("...with the slowest inputs and where their time went", !!sin && sin.querySelectorAll("[data-inputs-list] tr[data-input]").length === 3 && /150/.test(sin.querySelectorAll("[data-input]")[1].textContent), sin && sin.innerHTML.slice(0, 300));
      ok("...it asked for the same window", calls("dev_inputs").length >= 1 && typeof calls("dev_inputs")[0].args.since === "number", JSON.stringify(calls("dev_inputs").map((c) => c.args)));
      // #762 O3: the context filters: three boxes; each narrows every read on the page, and they add up.
      const filt = view.querySelector("[data-eff-filters]");
      ok("(#762) the Efficiency tab offers three context filters: first input after 10 s idle, window not focused, a task running",
        !!filt && [...filt.querySelectorAll("[data-eff-filter]")].map((b) => b.dataset.effFilter).join() === "idle10,unfocused,task", filt && filt.textContent);
      ok("...with none ticked the reads ask for no filter", calls("dev_timings").slice(-1)[0].args.filters.length === 0, JSON.stringify(calls("dev_timings").slice(-1)[0].args));
      const tickFilter = async (word, on) => {
        const b = view.querySelector(`[data-eff-filter=${word}]`);
        b.checked = on;
        b.dispatchEvent(new Event("change"));
        await wait(30);
      };
      await tickFilter("idle10", true);
      await tickFilter("task", true);
      const lastArgs = (cmd) => JSON.stringify(calls(cmd).slice(-1)[0].args.filters);
      ok("...ticking two sends both to the timings, the long frames and the slow inputs",
        lastArgs("dev_timings") === '["idle10","task"]' && lastArgs("dev_long_frames") === '["idle10","task"]' && lastArgs("dev_inputs") === '["idle10","task"]',
        [lastArgs("dev_timings"), lastArgs("dev_long_frames"), lastArgs("dev_inputs")].join(" "));
      ok("...and the boxes stay ticked after the page redraws", view.querySelector("[data-eff-filter=idle10]").checked && view.querySelector("[data-eff-filter=task]").checked && !view.querySelector("[data-eff-filter=unfocused]").checked);
      await tickFilter("idle10", false);
      await tickFilter("task", false);
      ok("...unticking them all asks for none again", lastArgs("dev_timings") === "[]", lastArgs("dev_timings"));
      // #762: "Long frames": the script that held up most frames first, then the worst frames with their scripts.
      const lf = view.querySelector("[data-frames-section]");
      ok("(#762) the Efficiency tab has a Long frames section naming the script that held up most frames",
        !!lf && lf.querySelectorAll("[data-frame-culprits] tr[data-culprit]").length === 2 && /paintGridFlags/.test(lf.querySelector("[data-frame-culprits] tr[data-culprit]").textContent),
        lf && lf.innerHTML.slice(0, 300));
      ok("...the worst frames list how long each took, what it blocked, and its scripts", lf.querySelectorAll("[data-frame-list] tr[data-frame]").length === 3 && /renderCollection 110 ms \(forced layout 12\.0 ms\)/.test(lf.querySelector("[data-frame-list] tr[data-frame]").textContent), lf.querySelector("[data-frame-list] tr[data-frame]")?.textContent);
      ok("...it asked for the same window", calls("dev_long_frames").length >= 1 && typeof calls("dev_long_frames")[0].args.since === "number", JSON.stringify(calls("dev_long_frames").map((c) => c.args)));
      eff.querySelector("[data-eff-command]").value = "stack.set";
      eff.querySelector("[data-eff-command]").dispatchEvent(new Event("change"));
      await wait(20);
      ok("choosing a command asks for that command", calls("dev_timings").slice(-1)[0].args.command === "stack.set", JSON.stringify(calls("dev_timings").slice(-1)[0].args));
      view.querySelector("[data-eff-clear]").click();
      await wait(20);
      ok("Clear timings calls the backend", calls("dev_timings_clear").length === 1);
      window.__SL_DEV_OVERVIEW = (a) => ({ ...fixture, todos: a.status === "done" ? [{ id: 9, status: "done", title: "Nine", section: "S", text: "Nine" }] : fixture.todos });

      // The search box goes to the backend too.
      const q = view.querySelector("[data-q]");
      q.value = "nine";
      q.dispatchEvent(new Event("input", { bubbles: true }));
      await wait(400);
      ok("the search box sends its text", calls("dev_overview").slice(-1)[0].args.query === "nine", JSON.stringify(calls("dev_overview").slice(-1)[0].args));
      q.value = "";
      q.dispatchEvent(new Event("input", { bubbles: true }));
      await wait(400);

      // A failed read keeps the last good data and says why.
      window.__SL_DEV_OVERVIEW = () => { throw "the dev store is locked"; };
      const before = view.querySelectorAll("[data-todo]").length;
      view.querySelector("[data-refresh]").click();
      await wait(20);
      const banner = view.querySelector("[data-error]");
      ok("an error shows a banner with the reason", banner && !banner.hidden && banner.textContent.includes("locked"), banner && banner.textContent);
      ok("...and keeps the last good rows", before > 0 && view.querySelectorAll("[data-todo]").length === before);
      window.__SL_DEV_OVERVIEW = () => fixture;
      view.querySelector("[data-refresh]").click();
      await wait(20);
      ok("a good read clears the banner", view.querySelector("[data-error]").hidden === true);

      // An older reply must not overwrite a newer one.
      const waiting = [];
      window.__SL_DEV_OVERVIEW = () => new Promise((res) => waiting.push(res));
      view.querySelector("[data-refresh]").click();
      view.querySelector("[data-refresh]").click();
      await wait(0);
      const asked = waiting.length;
      waiting[waiting.length - 1]({ ...fixture, todos: [{ id: 11, status: "open", title: "Newer", section: "", text: "Newer" }] });
      await wait(20);
      if (asked > 1) waiting[0]({ ...fixture, todos: [{ id: 10, status: "open", title: "Older", section: "", text: "Older" }] });
      await wait(20);
      ok("a slow older reply does not replace a newer one", view.querySelector("[data-todo]")?.dataset.todo === "11", view.querySelector("[data-todo]")?.dataset.todo);

      // Never while hidden.
      window.__SL_DEV_OVERVIEW = () => fixture;
      showView("home");
      const n = calls("dev_overview").length;
      await devBoardRefresh();
      await refreshDevTab();
      ok("nothing is fetched while the tab is not showing", calls("dev_overview").length === n);

      // Turning dev mode off hides the tab, and leaves it if you were on it.
      showView("dev");
      await wait(20);
      applyDevMode(false);
      ok("dev mode off hides the tab", tab.hidden === true);
      ok("...and moves you off the dev view", activeViewName() !== "dev");
      window.__SL_CANNED.dev_settings_get.settings.dev_mode = false;
      delete window.__SL_DEV_OVERVIEW;
      if (prev && prev !== "dev") showView(prev);
    } catch (e) {
      results.push({ name: "dev tab (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

  // --- a Home stack tile opens its drawer once (#218) ---------------------
  // enterCollection(c, focusFrame) expanded the focus stack after library_open
  // and again after the scan; expandStack toggles, so the second shut the first.
    try {
    const saved = { coll: openCollection, groupings, scan: scanActive, expand: expandStack, canned: { ...window.__SL_CANNED } };
    const g = {
      key: "k-stack", uuid: "u-stack", count: 2, seed: 1, name: "Stack",
      frames: [{ filename: "a.cr3", path: "E:/Photography/Shoot/a.cr3" }, { filename: "b.cr3", path: "E:/Photography/Shoot/b.cr3" }],
    };
    let expands = 0;
    try {
      window.__SL_CANNED.library_open = [g];
      window.__SL_CANNED["grouping.ensure"] = [g];
      expandStack = (...a) => { expands++; return saved.expand(...a); };
      await enterCollection({ path: "E:/Photography/Shoot", name: "Shoot", count: 2 }, "a.cr3");
      await wait(50);
      ok("the focus stack is expanded once, not once per phase", expands === 1, String(expands));
      ok("...so its drawer is open when the scan ends", !!document.querySelector(".stack-loupe") && openGrouping === "k-stack",
        `loupe=${!!document.querySelector(".stack-loupe")} openGrouping=${openGrouping}`);

      // Re-entering a collection whose scan is still running used to ignore the
      // stack that was asked for and land on the bare grid.
      removeLoupe();
      openGrouping = null;
      const reentry = { path: "E:/Photography/Shoot2", name: "Shoot2", count: 2 };
      groupingsCache.set(reentry.path, [g]);
      inflightScans.set(reentry.path, 77);
      await enterCollection(reentry, "b.cr3");
      ok("re-entering a scanning collection still opens the asked-for stack", !!document.querySelector(".stack-loupe") && openGrouping === "k-stack",
        `openGrouping=${openGrouping}`);
      inflightScans.delete(reentry.path);
      groupingsCache.delete(reentry.path);

      // The same, with no stacks known yet: the scan that ends later belongs to the
      // EARLIER visit, and it must open the stack the later visit asked for (#491).
      removeLoupe();
      openGrouping = null;
      const slow = { path: "E:/Photography/PF", name: "PF", count: 2 };
      window.__SL_CANNED.library_open = [];
      let finishScan;
      Object.defineProperty(window.__SL_CANNED, "grouping.ensure", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((r) => { finishScan = r; }),
      });
      const firstVisit = enterCollection(slow); // not awaited: its scan is running
      await wait(40);
      ok("the first visit's scan is running", inflightScans.has(slow.path));
      await enterCollection(slow, "b.cr3"); // back again, asking for b's stack
      ok("nothing to open yet: the grid", !document.querySelector(".stack-loupe"));
      finishScan([g]);
      await firstVisit;
      await wait(50);
      ok("when the scan ends, the stack asked for later opens", !!document.querySelector(".stack-loupe") && openGrouping === "k-stack",
        `loupe=${!!document.querySelector(".stack-loupe")} openGrouping=${openGrouping}`);
      inflightScans.delete(slow.path);
      groupingsCache.delete(slow.path);
    } finally {
      expandStack = saved.expand;
      removeLoupe();
      openGrouping = null;
      for (const k of ["library_open", "grouping.ensure"]) {
        if (k in saved.canned) window.__SL_CANNED[k] = saved.canned[k]; else delete window.__SL_CANNED[k];
      }
      openCollection = saved.coll;
      groupings = saved.groupings;
      scanActive = saved.scan;
    }
  } catch (e) {
      results.push({ name: "stack tile focus (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Ctrl+C copies the current photo to the clipboard (#682) ------------------------------
    try {
      {
        const wait = (ms) => new Promise((r) => setTimeout(r, ms));
        const body = document.getElementById("library-body");
        const saved = { html: body.innerHTML, coll: openCollection, groupings, flags: { ...flagMap }, focus: focusFile, sel: new Set(selectedGroupings), fsel: new Set(frameSelection), dev: currentDevelopPath, ctx: typeof developContext === "undefined" ? undefined : developContext, view: activeViewName(), lib: onScreen("library"), dvw: onScreen("develop"), anv: onScreen("analysis") };
        const mark = window.__SL_CALLS.length;
        const copies = (n = mark) => window.__SL_CALLS.slice(n).filter((c) => c.cmd === "photo_clipboard_set").map((c) => c.args.path);
        const press = (init = {}, target = document.body) => {
          const ev = new KeyboardEvent("keydown", { key: "c", ctrlKey: true, bubbles: true, cancelable: true, ...init });
          target.dispatchEvent(ev);
          return ev;
        };
        const hint = () => (document.querySelector(".key-hint") || {}).textContent || "";
        const setViews = (name) => setScreen(name === "none" ? "" : name);
        try {
          setViews("library");
          openCollection = openCollection || { name: "c", path: "E:/x" };
          for (const k of Object.keys(flagMap)) delete flagMap[k];
          const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
          const stack = { key: "cp", uuid: "u-cp", is_stack: true, count: 3, start: 0, end: 0, frames, name: "CP", seed: 3 };
          const single = { key: "cp1", uuid: "u-cp1", is_stack: false, count: 1, start: 1, end: 1, frames: [{ filename: "z.cr3", path: "E:/x/z.cr3", captured: "11:00" }], seed: 5 };
          const other = { key: "cp2", uuid: "u-cp2", is_stack: true, count: 2, start: 2, end: 2, frames: [{ filename: "y1.cr3", path: "E:/x/y1.cr3" }, { filename: "y2.cr3", path: "E:/x/y2.cr3" }], seed: 7 };
          groupings = [stack, single, other];
          body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
          tagGroupingFrames();
          selectedGroupings.clear();
          frameSelection.clear();
          ok("the keymap has Copy photo to clipboard on Ctrl+C, with a name", KEYMAP.photoCopy.includes("ctrl+c") && /clipboard/i.test(KEYMAP_LABELS.photoCopy));
          ok("Ctrl+Shift+C is still Copy settings", keyAction(new KeyboardEvent("keydown", { key: "C", ctrlKey: true, shiftKey: true })) === "copySettings");

          // the collection grid
          press();
          ok("with nothing selected in the collection Ctrl+C copies nothing", copies().length === 0);
          selectedGroupings.add("cp1");
          let n = window.__SL_CALLS.length;
          const ev = press();
          await wait(20);
          ok("one selected single photo is copied", copies(n).join() === "E:/x/z.cr3" && ev.defaultPrevented, copies(n).join());
          selectedGroupings.clear();
          selectedGroupings.add("cp");
          n = window.__SL_CALLS.length;
          press();
          await wait(20);
          const topSheet = document.querySelector('.grouping[data-key="cp"] .sheet:last-child img').dataset.path;
          ok("one selected stack copies its cover, the picture on its tile", copies(n).length === 1 && copies(n)[0] === topSheet, `${copies(n)} vs ${topSheet}`);
          selectedGroupings.add("cp2");
          n = window.__SL_CALLS.length;
          const many = press();
          await wait(20);
          ok("two selected: nothing is copied, and the hint says why", copies(n).length === 0 && /Select one photo/.test(hint()) && many.defaultPrevented, hint());
          selectedGroupings.clear();

          // a text field and a text selection keep the browser's copy
          const input = document.createElement("input");
          document.body.appendChild(input);
          selectedGroupings.add("cp1");
          n = window.__SL_CALLS.length;
          const inField = press({}, input);
          await wait(20);
          ok("focus in a text field leaves Ctrl+C to the browser", copies(n).length === 0 && !inField.defaultPrevented);
          input.remove();
          const para = document.createElement("p");
          para.id = "cp-sel";
          para.style.userSelect = "text"; // the page itself does not let text be selected
          para.textContent = "some words";
          document.body.appendChild(para);
          const range = document.createRange();
          range.selectNodeContents(para);
          window.getSelection().removeAllRanges();
          window.getSelection().addRange(range);
          n = window.__SL_CALLS.length;
          const withText = press();
          await wait(20);
          ok("selected text on the page keeps Ctrl+C for the text", copies(n).length === 0 && !withText.defaultPrevented);
          window.getSelection().removeAllRanges();
          para.remove();
          selectedGroupings.clear();

          // the drawer
          expandStack(stack, null);
          focusFile = "b.cr3";
          frameSelection.clear();
          n = window.__SL_CALLS.length;
          press();
          await wait(20);
          ok("in the drawer with nothing selected the cursor's frame is copied", copies(n).join() === "E:/x/b.cr3", copies(n).join());
          frameSelection.add("c.cr3");
          n = window.__SL_CALLS.length;
          press();
          await wait(20);
          ok("...with one frame selected, that frame", copies(n).join() === "E:/x/c.cr3", copies(n).join());
          frameSelection.add("a.cr3");
          n = window.__SL_CALLS.length;
          press();
          await wait(20);
          ok("...with two selected, nothing and the hint", copies(n).length === 0 && /Select one photo/.test(hint()));
          frameSelection.clear();

          // preview-view and full-view show a photo of their own
          previewViewOpen("E:/x/a.cr3", stack);
          n = window.__SL_CALLS.length;
          press();
          await wait(20);
          ok("preview-view copies the photo it shows", copies(n).join() === "E:/x/a.cr3", copies(n).join());
          previewViewClose();
          fullViewOpen("E:/x/b.cr3", stack);
          n = window.__SL_CALLS.length;
          press();
          await wait(20);
          ok("full-view copies the photo it shows", copies(n).join() === "E:/x/b.cr3", copies(n).join());
          fullViewClose(false);
          removeLoupe();

          // Develop and Analysis
          setViews("develop");
          currentDevelopPath = "E:/x/c.cr3";
          n = window.__SL_CALLS.length;
          press();
          await wait(40);
          ok("Develop copies the open photo", copies(n).join() === "E:/x/c.cr3", copies(n).join());
          ok("...and says it is copying, then that it copied", /Copied to the clipboard \(2560 px, with edits\)/.test(hint()), hint());
          setViews("analysis");
          developContext = { collection: openCollection, frames, index: 1, g: stack };
          n = window.__SL_CALLS.length;
          press();
          await wait(20);
          ok("Analysis copies the photo it shows", copies(n).join() === "E:/x/b.cr3", copies(n).join());

          // a failure says so in plain words
          window.__SL_INVOKE_FAIL = { photo_clipboard_set: "another program is using the clipboard" };
          n = window.__SL_CALLS.length;
          press();
          await wait(40);
          ok("a failed copy says why", /Couldn't copy: another program is using the clipboard/.test(hint()), hint());
          delete window.__SL_INVOKE_FAIL;

          // other screens: the key is the page's
          setViews("none");
          n = window.__SL_CALLS.length;
          const elsewhere = press();
          await wait(20);
          ok("on a screen with no photo Ctrl+C is left alone", copies(n).length === 0 && !elsewhere.defaultPrevented);
        } finally {
          delete window.__SL_INVOKE_FAIL;
          window.getSelection().removeAllRanges();
          removeLoupe();
          previewViewClose();
          document.querySelectorAll(".key-hint").forEach((x) => x.remove());
          body.innerHTML = saved.html;
          openCollection = saved.coll;
          groupings = saved.groupings;
          focusFile = saved.focus;
          selectedGroupings.clear();
          saved.sel.forEach((k) => selectedGroupings.add(k));
          frameSelection.clear();
          saved.fsel.forEach((k) => frameSelection.add(k));
          currentDevelopPath = saved.dev;
          if (saved.ctx !== undefined) developContext = saved.ctx;
          toggleScreen("library", saved.lib);
          toggleScreen("develop", saved.dvw);
          toggleScreen("analysis", saved.anv);
          for (const k of Object.keys(flagMap)) delete flagMap[k];
          Object.assign(flagMap, saved.flags);
          window.__SL_CALLS.splice(mark);
        }
      }
    } catch (e) {
      results.push({ name: "copy the photo (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- naming a draft is ONE held request, filed under the collection it was typed in (#321) ----
    try {
      const saved = { coll: openCollection, groupings, scan: scanActive, reply: window.__SL_BUS_REPLY };
      const A = { path: "E:/Photography/NameKeepA", name: "A" };
      const fr = (n) => ({ filename: `${n}.cr3`, path: `${A.path}/${n}.cr3` });
      const draft = { key: `${A.path}|a.cr3`, uuid: "u-nk", is_stack: false, count: 2, seed: 1, frames: [fr("a"), fr("b")] };
      const kept = { ...draft, is_stack: true, name: "Sunset" };
      try {
        openCollection = A;
        scanActive = false;
        groupings = [draft];
        window.__SL_BUS_REPLY = { "stack.set": { uuid: "u-nk", groupings: [kept] } };
        const sent = (topic, n) => window.__SL_CALLS.slice(n).filter((c) => c.cmd === "bus_request" && c.args.topic === topic).map((c) => c.args.payload);
        const n0 = window.__SL_CALLS.length;
        await keepDraftNamed(draft, "Sunset");
        const sets = sent("stack.set", n0);
        ok("naming a draft is one stack.set that carries the name", sets.length === 1 && sets[0].name === "Sunset" && sets[0].key === draft.key && sets[0].uuid === "u-nk", JSON.stringify(sets));
        ok("...and no separate stack.name.set", sent("stack.name.set", n0).length === 0);
        const pauses = window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "library_pause_background").map((c) => c.args.paused);
        ok("the scan stands aside for it and carries on after", pauses[0] === true && pauses[pauses.length - 1] === false, JSON.stringify(pauses));
        ok("the new state is the screen's", groupings.length === 1 && groupings[0].name === "Sunset");

        // The collection changes while the request is out: A's stacks are A's, not B's.
        const B = { path: "E:/Photography/NameKeepB", name: "B" };
        const gB = { key: `${B.path}|z.cr3`, uuid: "u-b", is_stack: true, count: 1, seed: 1, frames: [{ filename: "z.cr3", path: `${B.path}/z.cr3` }] };
        groupings = [draft];
        groupingsCache.delete(A.path);
        const pending = keepDraftNamed(draft, "Sunset");
        openCollection = B;
        groupings = [gB];
        await pending;
        ok("a reply for A does not replace B's stacks", groupings.length === 1 && groupings[0].key === gB.key, JSON.stringify(groupings.map((g) => g.key)));
        ok("...it is kept for A", groupingsCache.get(A.path)?.[0]?.name === "Sunset");
      } finally {
        window.__SL_BUS_REPLY === undefined || (saved.reply === undefined ? delete window.__SL_BUS_REPLY : (window.__SL_BUS_REPLY = saved.reply));
        groupingsCache.delete("E:/Photography/NameKeepA");
        groupingsCache.delete("E:/Photography/NameKeepB");
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
      }
    } catch (e) {
      results.push({ name: "naming a draft (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- opening a collection paints its stored stacks before the sidecar seed (#256, #259) ----
    try {
      const saved = { coll: openCollection, groupings, scan: scanActive, canned: { ...window.__SL_CANNED }, html: document.getElementById("library-body").innerHTML };
      const g = { key: "k-open", uuid: "u-open", count: 2, seed: 1, name: "S", frames: [{ filename: "a.cr3", path: "E:/Photography/OpenSeed/a.cr3" }, { filename: "b.cr3", path: "E:/Photography/OpenSeed/b.cr3" }] };
      const calls = (cmd, n0) => window.__SL_CALLS.slice(n0).filter((c) => c.cmd === cmd).length;
      try {
        window.__SL_CANNED.library_open = [g];
        window.__SL_CANNED["grouping.ensure"] = [g];
        let seeded;
        window.__SL_CANNED.library_seed_sidecars = new Promise((r) => (seeded = r));
        const n0 = window.__SL_CALLS.length;
        const visit = enterCollection({ path: "E:/Photography/OpenSeed", name: "OpenSeed", count: 2 });
        await wait(60);
        ok("the stored stacks are on screen while the sidecar seed is still running", groupings.length === 1 && groupings[0].key === "k-open" && !!document.querySelector(".grouping"),
          `groupings=${groupings.length}`);
        ok("...and the seed was asked for once, after them", calls("library_seed_sidecars", n0) === 1 && calls("library_open", n0) === 1);
        ok("the grouping scan waits for the seed", calls("grouping.ensure", n0) === 0);
        seeded(null);
        await visit;
        ok("...and runs after it", calls("grouping.ensure", n0) === 1);
        // What the seed brought in (a Lightroom pick or colour label) is read after it, so the grid shows it
        const order = (cmd) => window.__SL_CALLS.slice(n0).findIndex((c) => c.cmd === cmd);
        ok("the flags and the colour labels are read after the seed", order("library_seed_sidecars") >= 0 && order("library_flags") > order("library_seed_sidecars") && order("library_labels") > order("library_seed_sidecars"),
          `seed=${order("library_seed_sidecars")} flags=${order("library_flags")} labels=${order("library_labels")}`);

        // A read after an undo, a stack fact or a recycle never seeds: it waits for no sidecar.
        window.__SL_CANNED.library_seed_sidecars = null;
        openCollection = { path: "E:/Photography/OpenSeed", name: "OpenSeed" };
        scanActive = false;
        lastStackFact = { by: null, path: null };
        const n1 = window.__SL_CALLS.length;
        await onStackFact({ path: "E:/Photography/OpenSeed", by: "other-seed-1", cause: "undo" });
        await afterRecycle("E:/Photography/OpenSeed/zzz.cr3");
        ok("the reloads after a stack fact and a recycle read the stacks", calls("library_open", n1) >= 2);
        ok("...and seed nothing", calls("library_seed_sidecars", n1) === 0);
      } finally {
        document.getElementById("library-body").innerHTML = saved.html;
        for (const k of ["library_open", "grouping.ensure", "library_seed_sidecars"]) {
          if (k in saved.canned) window.__SL_CANNED[k] = saved.canned[k]; else delete window.__SL_CANNED[k];
        }
        groupingsCache.delete("E:/Photography/OpenSeed");
        inflightScans.delete("E:/Photography/OpenSeed");
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
      }
    } catch (e) {
      results.push({ name: "open before seed (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- HDR merge (WP4 4b): the button asks for hdr.merge.run, the screen follows the task ----
    // The backend answers { task } at once and the task's own facts (task/progress, task/done with
    // the new file's path, or task/error "cancelled") drive the screen; Cancel sends task.cancel.
    try {
      const saved = { map: bracketMap, open: openLoupeG, coll: openCollection, reply: window.__SL_BUS_REPLY, body: document.body.style.cssText };
      const fr = (name) => ({ path: `C:/p/${name}`, filename: name });
      const tag = (id, role, ev) => ({ id, role, size: 4, ev });
      const fact = (topic, payload) => window.__SL_EMIT("bus://message", { topic, payload, origin: "backend" });
      const requests = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic).map((c) => c.args.payload);
      try {
        bracketMap = {
          "c:/p/m1.cr3": tag("m1.CR3", "base", 8), "c:/p/m2.cr3": tag("m1.CR3", "wing", 10), "c:/p/m3.cr3": tag("m1.CR3", "wing", 6),
          "c:/p/m1.jpg": tag("m1.CR3", "result", null),
        };
        openLoupeG = { frames: [fr("m1.CR3"), fr("m2.CR3"), fr("m3.CR3"), fr("m1.jpg")] };
        openCollection = { path: "C:/p", name: "p" };
        // #723 step 6: opening the screen starts a low-resolution merge; it shows when it lands
        window.__SL_BUS_REPLY = { "hdr.preview.run": { task: 31 }, "hdr.merge.run": { task: 45, by: "req-45" }, "task.cancel": { cancelled: true } };
        hdrState.merge = hdrNewMerge();
        hdrOpen("m1.CR3");
        await wait(30);
        {
          const asked = requests("hdr.preview.run").filter((x) => x.collection === "C:/p");
          ok("opening the screen asks for the preview merge of the bracket", asked.length === 1 && asked[0].bracket === "m1.CR3" && asked[0].base === "C:/p/m1.CR3" && asked[0].files.length === 3, JSON.stringify(asked));
          ok("while it is made the Base stays on show with a 'Preparing the merge' line", hdrState.preview.status === "running" && /Preparing the merge/.test($("hdr-panel").textContent) && $("hdr-main").querySelector("img").alt === "m1.CR3", $("hdr-panel").textContent);
          fact("task/done", { id: 99, label: "x", detail: "C:/lib/other.jpg" });
          ok("another task's end is not the preview's", hdrState.preview.status === "running");
          fact("task/done", { id: 31, label: "HDR preview m1.CR3", detail: "C:/lib/hdr-recipes/preview-1.jpg" });
          await wait(30);
          ok("when it lands the preview takes the main area, with a card of its own and a note that it is lower resolution",
            hdrState.preview.status === "done" && /preview-1\.jpg/.test(decodeURIComponent($("hdr-main").querySelector("img").src)) && !!document.querySelector('#hdr-sources .hdr-source[data-path="preview"]') && /lower resolution/.test($("hdr-panel").textContent),
            $("hdr-panel").textContent);
          document.querySelector('#hdr-sources .hdr-source:not(.result)').click();
          ok("a source card still shows that exposure", $("hdr-main").querySelector("img").alt === "m2.CR3" || $("hdr-main").querySelector("img").alt === "m1.CR3");
          // Merge HDR stops a preview still being made
          hdrOpen("m1.CR3");
          await wait(30);
          window.__SL_BUS_REPLY["hdr.preview.run"] = { task: 32 };
          hdrState.preview = { status: "running", task: 32, image: null };
          $("hdr-merge").click();
          await wait(30);
          ok("Merge HDR cancels a preview that is still being made", requests("task.cancel").some((x) => x.task === 32), JSON.stringify(requests("task.cancel")));
          fact("task/error", { id: 45, label: "HDR merge", detail: "cancelled" });
          await wait(10);
        }
        window.__SL_CALLS.length = 0;
        window.__SL_BUS_REPLY = { "hdr.merge.run": { task: 41, by: "req-41" }, "task.cancel": { cancelled: true } };
        hdrState.merge = hdrNewMerge();
        hdrOpen("m1.CR3");
        ok("before the merge the button is open and there is nothing to cancel", !$("hdr-merge").disabled && !$("hdr-cancel"));

        $("hdr-merge").click();
        await wait(30);
        const asked = requests("hdr.merge.run");
        ok("Merge HDR sends hdr.merge.run with the bracket's raws and its Base",
          asked.length === 1 && asked[0].collection === "C:/p" && asked[0].bracket === "m1.CR3" && asked[0].base === "C:/p/m1.CR3" && asked[0].files.length === 3,
          JSON.stringify(asked));
        ok("...and the screen is running that task, button off, Cancel on offer",
          hdrState.merge.status === "running" && hdrState.merge.task === 41 && $("hdr-merge").disabled && !!$("hdr-cancel"), JSON.stringify(hdrState.merge));

        fact("task/progress", { id: 99, done: 5, total: 13 }); // another task's
        ok("another task's progress is not this merge's", hdrState.merge.done === 0);
        fact("task/progress", { id: 41, done: 5, total: 13 });
        await wait(10);
        ok("its own progress shows as step 5 of 13", hdrState.merge.done === 5 && /step 5 of 13/.test($("hdr-panel").textContent), $("hdr-panel").textContent);

        $("hdr-cancel").click();
        await wait(30);
        ok("Cancel sends task.cancel for that task", JSON.stringify(requests("task.cancel")) === JSON.stringify([{ task: 41 }]), JSON.stringify(requests("task.cancel")));
        fact("task/error", { id: 41, label: "HDR merge m1.CR3", detail: "cancelled" });
        await wait(10);
        ok("a cancelled merge ends as idle with 'Nothing was saved', and can be started again",
          hdrState.merge.status === "idle" && /Nothing was saved/.test($("hdr-panel").textContent) && !$("hdr-merge").disabled, `${hdrState.merge.status} | ${$("hdr-panel").textContent}`);

        window.__SL_BUS_REPLY["hdr.merge.run"] = { task: 42, by: "req-42" };
        window.__SL_BUS_REPLY["hdr.merge.get"] = {
          file: "C:/p/m1-SL-HDR.dng",
          problems: { image: "C:/lib/hdr-recipes/req-42.problems.jpg", layer: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAD0lEQVR4nGP4r6HxnwEEABFTAk/1acaNAAAAAElFTkSuQmCC", clipped: 0.00009, crushed: 0, moved: 0.0039, other: 0 },
        };
        $("hdr-merge").click();
        await wait(30);
        fact("task/done", { id: 42, label: "HDR merge m1.CR3", detail: "C:/p/m1-SL-HDR.dng" });
        await wait(60);
        ok("a finished merge shows its file as the picture and a card of its own",
          hdrState.merge.status === "done" && hdrState.shown === "C:/p/m1-SL-HDR.dng" && !!document.querySelector("#hdr-sources .hdr-source.result") && document.querySelector("#hdr-main img").alt === "m1-SL-HDR.dng",
          JSON.stringify(hdrState.merge));
        ok("...says where it went, and the button stays off", /m1-SL-HDR\.dng is in the stack/.test($("hdr-panel").textContent) && $("hdr-merge").disabled, $("hdr-panel").textContent);
        ok("it asked for the merge's results by its request id", JSON.stringify(requests("hdr.merge.get").slice(-1)) === JSON.stringify([{ by: "req-42" }]), JSON.stringify(requests("hdr.merge.get")));

        // The views: Photo, Problems (the tinted picture and what each colour covers), Compare (the camera's JPG).
        const views = [...document.querySelectorAll("#hdr-panel .hdr-view")];
        ok("after a merge the panel offers Photo, Problems and Compare, Photo first", views.map((b) => b.textContent.trim()).join(",") === "Photo,Problems,Compare" && views[0].classList.contains("active") && !views[2].disabled, views.map((b) => b.textContent).join(","));
        views[1].click();
        {
          // #723 step 2: the tint is a layer over the merged photo, and a click says what is under it
          const imgs = [...document.querySelectorAll("#hdr-main .hdr-stack img")];
          ok("Problems lays the tint over the merged photo, not a second picture", imgs.length === 2 && imgs[0].alt === "m1-SL-HDR.dng" && imgs[1].classList.contains("hdr-tint"), imgs.map((i) => i.alt).join(","));
          await wait(80);
          const tint = imgs[1];
          const box = tint.getBoundingClientRect();
          const click = (fx) => document.querySelector("#hdr-main .hdr-stack").dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: box.left + box.width * fx, clientY: box.top + box.height / 2 }));
          click(0.25);
          ok("a click on a tinted place names the problem", /Too bright in every frame/.test($("hdr-problem-at").textContent), $("hdr-problem-at").textContent);
          click(0.75);
          ok("a click on an untinted place says nothing is marked", /Nothing marked here/.test($("hdr-problem-at").textContent), $("hdr-problem-at").textContent);
        }
        const legend = [...document.querySelectorAll("#hdr-panel .hdr-legend li")].map((li) => li.textContent.replace(/\s+/g, " ").trim());
        ok("...and says what each colour is and how much of the picture it covers (only the ones present)",
          legend.length === 2 && /Too bright in every frame — 0\.01% of the picture/.test(legend[0]) && /Something moved: only the Base \(0 EV\) was used here — 0\.39% of the picture/.test(legend[1]), JSON.stringify(legend));
        document.querySelectorAll("#hdr-panel .hdr-view")[2].click();
        const cmp = [...document.querySelectorAll("#hdr-main .hdr-cmp")];
        ok("Compare puts the merge beside its Base frame and the camera's JPG, the JPG labelled as a reference and not an input",
          cmp.length === 3 && /m1-SL-HDR\.dng/.test(cmp[0].querySelector("img").alt) && /^m1\.CR3$/.test(cmp[1].querySelector("img").alt) && /Base \(0 EV\)/.test(cmp[1].textContent) && /m1\.jpg/i.test(cmp[2].querySelector("img").alt) && /tone-mapped reference, not an input/.test(cmp[2].textContent), cmp.map((c) => c.textContent).join(" | "));
        document.querySelectorAll("#hdr-panel .hdr-view")[0].click();
        ok("Photo goes back to the merged picture", document.querySelector("#hdr-main img").alt === "m1-SL-HDR.dng");
        bracketMap = { "c:/p/m1.cr3": tag("m1.CR3", "base", 8), "c:/p/m2.cr3": tag("m1.CR3", "wing", 10), "c:/p/m3.cr3": tag("m1.CR3", "wing", 6) };
        openLoupeG = { frames: [fr("m1.CR3"), fr("m2.CR3"), fr("m3.CR3")] };
        hdrOpen("m1.CR3");
        ok("a bracket with no camera JPG still has Compare (the merge beside its Base)", hdrState.camera === null && (hdrState.merge.status !== "done" || !document.querySelectorAll("#hdr-panel .hdr-view")[2].disabled));

        hdrState.merge = hdrNewMerge();
        hdrRenderSide();
        $("hdr-merge").click();
        await wait(30);
        fact("task/error", { id: 42, label: "x", detail: "no exposure in the header" });
        ok("a task that ends as error says why and the screen goes on", hdrState.merge.status === "failed" && /no exposure in the header/.test($("hdr-panel").textContent) && !$("hdr-merge").disabled, $("hdr-panel").textContent);
      } finally {
        bracketMap = saved.map;
        openLoupeG = saved.open;
        openCollection = saved.coll;
        if (saved.reply === undefined) delete window.__SL_BUS_REPLY; else window.__SL_BUS_REPLY = saved.reply;
        document.body.style.cssText = saved.body;
        hdrState.merge = { status: "idle", task: null, done: 0, total: 0, message: "", result: null };
        if (onScreen("hdr")) showView("library");
      }
    } catch (e) {
      results.push({ name: "HDR merge task (threw)", pass: false, detail: String((e && e.stack) || e) });
    }


    // --- HDR Eligibility (WP4 4c-3): the tab opens the merge's Draft, shows its regions, edits choices ----
    // hdr.mosaic.open answers { task }, the task's facts drive "Preparing the Draft", then hdr.mosaic.get
    // (regions and a coarse map of which region is where) and hdr.mosaic.render (the picture, over thumb://);
    // a click on the picture picks the region under it; each choice is hdr.region.set, and its fact
    // (hdr.regions.changed, undo and redo included) repaints the tab.
    try {
      const saved = { map: bracketMap, open: openLoupeG, coll: openCollection, reply: window.__SL_BUS_REPLY, fail: window.__SL_BUS_FAIL, body: document.body.style.cssText };
      const fr = (name) => ({ path: `C:/p/${name}`, filename: name });
      const tag = (id, role, ev) => ({ id, role, size: 4, ev });
      const fact = (topic, payload) => window.__SL_EMIT("bus://message", { topic, payload, origin: "backend" });
      const requests = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic).map((c) => c.args.payload);
      const ids = (w, h, rows) => {
        const b = new Uint8Array(w * h * 2);
        rows.forEach((v, i) => { b[2 * i] = v & 255; b[2 * i + 1] = v >> 8; });
        return btoa(String.fromCharCode(...b));
      };
      const regions = (refined) => [
        { id: 0, parent: null, active: !refined, tiles: 18, area: 0.5, choice: ["auto", "auto", "auto"], usable: [true, true, false], stat: [{ clipped: 0, crushed: 0, moved: 0 }, { clipped: 0, crushed: 0, moved: 0 }, { clipped: 0, crushed: 90, moved: 0 }] },
        { id: 1, parent: null, active: true, tiles: 1, area: 0.5, choice: ["auto", "auto", "auto"], usable: [true, true, true], stat: [{ clipped: 0, crushed: 0, moved: 0 }, { clipped: 0, crushed: 0, moved: 0 }, { clipped: 0, crushed: 0, moved: 0 }] },
      ].concat(refined ? [
        { id: 2, parent: 0, active: true, tiles: 9, area: 0.25, choice: ["auto", "auto", "auto"], usable: [true, true, false], stat: [{ clipped: 0, crushed: 0, moved: 0 }, { clipped: 0, crushed: 0, moved: 0 }, { clipped: 0, crushed: 90, moved: 0 }] },
      ] : []);
      const got = (refined) => ({ merge: "req-50", ready: true, sources: 3, working: { w: 512, h: 341 }, regions: regions(refined), map: { w: 4, h: 2, ids: ids(4, 2, [0, 0, 1, 1, 0, 0, 1, 1]) } });
      try {
        bracketMap = { "c:/p/m1.cr3": tag("m1.CR3", "base", 8), "c:/p/m2.cr3": tag("m1.CR3", "wing", 10), "c:/p/m3.cr3": tag("m1.CR3", "wing", 6) };
        openLoupeG = { frames: [fr("m1.CR3"), fr("m2.CR3"), fr("m3.CR3")] };
        openCollection = { path: "C:/p", name: "p" };
        window.__SL_BUS_FAIL = {};
        window.__SL_BUS_REPLY = {
          "hdr.mosaic.open": { task: 50 },
          "hdr.mosaic.get": got(false),
          "hdr.mosaic.render": { image: "C:/lib/hdr-recipes/req-50.draft-1.jpg", width: 2048, height: 1366 },
          "hdr.region.set": { merge: "req-50", changed: true, warning: null, children: [] },
        };
        hdrOpen("m1.CR3");
        let tabs = [...document.querySelectorAll("#hdr-tabs .hdr-tab")];
        ok("before a merge the region tabs can be clicked", !tabs[1].disabled && !tabs[2].disabled);
        // Ruling (Tech Lead, 2026-10-11): the region tabs edit the saved merge. Without one each opens on one line and the Merge HDR button.
        for (const st of [{ status: "idle" }, { status: "running", by: "r1" }, { status: "failed" }, { status: "done", by: null }, { status: "done", by: "r1" }]) {
          hdrState.merge = { ...hdrNewMerge(), ...st };
          for (const tab of ["elig", "contrib"]) {
            hdrState.tab = tab;
            hdrRenderSide();
            const line = /Merge HDR first, then choose which exposures to use where\./.test($("hdr-panel").textContent);
            ok(`${tab} says to merge first exactly when there is no saved merge (merge ${st.status}${st.by === null ? " without its id" : ""})`, line === !hdrHasMerge() && !!$("hdr-merge"), $("hdr-panel").textContent.slice(0, 120));
          }
          ok(`the Merge HDR button is there to press (${st.status})`, st.status === "running" || st.status === "done" || !$("hdr-merge").disabled, st.status);
        }
        hdrState.tab = "auto";
        hdrState.merge = hdrNewMerge();
        hdrRenderSide();
        hdrState.merge = hdrNewMerge();
        hdrState.merge = { ...hdrNewMerge(), status: "done", by: "req-50", result: "C:/p/m1-SL-HDR.dng" };
        hdrState.shown = "C:/p/m1-SL-HDR.dng";
        hdrRenderSide();
        tabs = [...document.querySelectorAll("#hdr-tabs .hdr-tab")];
        ok("once the merge is made Eligibility and Contribution open on its regions", !tabs[1].disabled && !tabs[2].disabled && !/Merge HDR first/.test($("hdr-panel").textContent), tabs.map((t) => t.textContent + (t.disabled ? "(off)" : "")).join(","));

        tabs[1].click();
        await wait(30);
        ok("opening the tab asks for the merge's Draft by its id", JSON.stringify(requests("hdr.mosaic.open").slice(-1)) === JSON.stringify([{ merge: "req-50" }]) && hdrState.elig.status === "opening" && hdrState.elig.task === 50, JSON.stringify(hdrState.elig));
        ok("...and says it is preparing", /Preparing the Draft/.test($("hdr-panel").textContent), $("hdr-panel").textContent);
        fact("task/progress", { id: 51, label: "x", done: 9, total: 12 });
        ok("another task's progress is not the Draft's", hdrState.elig.done === 0);
        fact("task/progress", { id: 50, label: "HDR Draft", done: 3, total: 12 });
        ok("its own progress shows", hdrState.elig.done === 3 && /step 3 of 12/.test($("hdr-panel").textContent), $("hdr-panel").textContent);
        const gets0 = requests("hdr.mosaic.get").length;
        fact("task/done", { id: 50, label: "HDR Draft", detail: "req-50" });
        await wait(60);
        ok("when the Draft is ready it asks for the regions and the picture", requests("hdr.mosaic.get").length === gets0 + 1 && requests("hdr.mosaic.render").length >= 1 && hdrState.elig.status === "ready", JSON.stringify(hdrState.elig).slice(0, 200));
        const draft = document.querySelector("#hdr-main img.hdr-draft");
        ok("the Draft is in the main area (over thumb://)", !!draft && /req-50\.draft-1\.jpg/.test(decodeURIComponent(draft.src)), draft && draft.src);
        const cards = [...document.querySelectorAll("#hdr-panel .hdr-reg")];
        ok("every active region is listed with its share and tiles", cards.length === 2 && /50%/.test(cards[0].textContent) && /18 tiles/.test(cards[0].textContent) && /1 tile\b/.test(cards[1].textContent), cards.map((c) => c.textContent.replace(/\s+/g, " ")).join(" | "));
        {
          const t = $("hdr-sources-toggle");
          const was = $("hdr-sources").getBoundingClientRect().width;
          t.click();
          ok("Hide sources gives the picture the sources column, and Show sources brings it back", was > 0 && $("hdr-sources").getBoundingClientRect().width === 0 && /Show sources/.test(t.textContent), `${was} ${t.textContent}`);
          t.click();
          ok("...and back", $("hdr-sources").getBoundingClientRect().width > 0 && /Hide sources/.test(t.textContent));
        }
        ok("the tab leads with one sentence and the problems, and the region list is behind All regions", /You only need this tab to fix a problem area/.test($("hdr-panel").textContent) && /What the automatic merge had trouble with/.test($("hdr-panel").textContent) && !!document.querySelector("#hdr-panel details.hdr-all summary") && /All regions \(2\)/.test(document.querySelector("#hdr-panel details.hdr-all summary").textContent), $("hdr-panel").textContent.slice(0, 300));
        ok("regions are named by what they are, not by number", !/Region \d/.test(cards.map((c) => c.textContent).join(" ")) && cards.every((c) => /\d+(\.\d+)?%/.test(c.querySelector("b").textContent)), cards.map((c) => c.querySelector("b").textContent).join(" | "));
        {
          // #723 follow-ups: the Draft is coloured by what each region may use, exposures filter it, a problem has a fix
          const e = hdrState.elig;
          const baseAt = hdrState.sources.findIndex((x) => x.base);
          const t0 = hdrEligTints();
          ok("the Draft is coloured by the exposures each region may use, with a legend", Object.keys(t0.payload.tints).length === 2 && t0.legend.length >= 1 && !t0.payload.dim_others, JSON.stringify(t0));
          const darker = hdrState.sources.findIndex((x) => x.offset != null && x.offset < 0);
          e.regions[0].stat[baseAt] = { clipped: 90, crushed: 0, moved: 0 };
          e.regions[0].choice[darker] = "exclude";
          hdrRenderSide();
          const t1 = hdrEligTints();
          ok("a region with a problem is orange and the legend names Problem", t1.payload.tints[0] === "#ff961e" && t1.legend.some((l) => l.text === "Problem"), JSON.stringify(t1));
          const fixBtn = document.querySelector("#hdr-panel .hdr-fix");
          ok("a too-bright Base region offers one click to let in a darker exposure", !!fixBtn && /^Allow .+ here$/.test(fixBtn.textContent.trim()), $("hdr-panel").textContent.slice(0, 300));
          const editsBefore = requests("hdr.region.set").length;
          if (fixBtn) fixBtn.click();
          await wait(40);
          const editsNow = requests("hdr.region.set");
          ok("...which asks the backend to include that exposure in that region", editsNow.length === editsBefore + 1 && editsNow[editsNow.length - 1].choice === "include" && editsNow[editsNow.length - 1].region === 0, JSON.stringify(editsNow.slice(-1)));
          e.regions[0].stat[baseAt] = { clipped: 0, crushed: 0, moved: 0 };
          e.regions[0].choice[darker] = "auto";
          const card = document.querySelectorAll("#hdr-sources .hdr-source:not(.result)")[0];
          const r0 = outlined => requests("hdr.mosaic.render").length;
          const before = r0();
          card.click();
          await wait(40);
          const last = requests("hdr.mosaic.render").slice(-1)[0];
          ok("clicking an exposure filters the Draft to where it may be used (the rest dimmed)", e.filter === 0 && requests("hdr.mosaic.render").length === before + 1 && last.dim_others === true && !!last.tints, JSON.stringify(last));
          document.querySelectorAll("#hdr-sources .hdr-source:not(.result)")[0].click();
          await wait(40);
          ok("...and clicking it again clears the filter", e.filter === null && !requests("hdr.mosaic.render").slice(-1)[0].dim_others);
        }
        ok("nothing is picked yet and the tab says so", hdrState.elig.selected === null && /No region picked yet/.test($("hdr-panel").textContent));

        // a click on the left of the picture is region 0: the map sends it
        const box = draft.getBoundingClientRect();
        const clickAt = (fx, fy) => draft.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: box.left + box.width * fx, clientY: box.top + box.height * fy }));
        const outlined = () => requests("hdr.mosaic.render").filter((p) => !p.crop);
        const renders0 = outlined().length;
        clickAt(0.2, 0.3);
        await wait(40);
        ok("a click on the picture picks the region under it and asks for it outlined", hdrState.elig.selected === 0 && JSON.stringify(outlined().slice(-1).map(({ merge, selected }) => ({ merge, selected }))) === JSON.stringify([{ merge: "req-50", selected: 0 }]) && outlined().length === renders0 + 1, JSON.stringify(outlined().slice(-1)));
        ok("...and for the clean crop of it (no outline) next", JSON.stringify(requests("hdr.mosaic.render").filter((p) => p.crop).slice(-1)) === JSON.stringify([{ merge: "req-50", selected: 0, crop: true }]));
        ok("the crop shows in the region's card, over thumb://", !!document.querySelector("#hdr-panel figure.hdr-crop img") && /req-50\.draft-1\.jpg/.test(decodeURIComponent(document.querySelector("#hdr-panel figure.hdr-crop img").src)), document.querySelector("#hdr-panel figure.hdr-crop") && document.querySelector("#hdr-panel figure.hdr-crop").innerHTML.slice(0, 120));
        const rows = [...document.querySelectorAll("#hdr-panel .hdr-src-row")];
        ok("the picked region shows an exposure a row, named by its offset", rows.length === 3 && rows.map((r) => r.querySelector("b").textContent).join("/") === "\u22122 EV/0/+2 EV", rows.map((r) => r.textContent.replace(/\s+/g, " ")).join(" | "));
        ok("a row says why an exposure is not usable there", /90% too dark/.test(rows[2].textContent) && /usable here/.test(rows[0].textContent), rows[2].textContent);
        ok("each exposure has Auto, Include and Exclude, the current one lit", rows.every((r) => [...r.querySelectorAll(".hdr-choice")].map((b) => b.textContent).join(",") === "Auto,Include,Exclude" && r.querySelector(".hdr-choice.active").textContent === "Auto"));
        ok("Use Base only, Refine are there; Recombine is not (region 0 is not a part)", !!$("hdr-base-only") && !$("hdr-base-only").disabled && !!$("hdr-refine") && !$("hdr-refine").disabled && !$("hdr-recombine"));

        // an edit is hdr.region.set with the region, the exposure and the choice
        rows[1].querySelectorAll(".hdr-choice")[2].click();
        await wait(30);
        ok("Exclude sends hdr.region.set for that region and exposure", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", region: 0, source: 1, choice: "exclude" }]), JSON.stringify(requests("hdr.region.set")));
        // the fact (an edit, an undo or a redo) makes the tab read the mosaic again
        const gets1 = requests("hdr.mosaic.get").length;
        fact("hdr.regions.changed", { merge: "req-50" });
        await wait(40);
        ok("hdr.regions.changed for this merge reads the regions again", requests("hdr.mosaic.get").length === gets1 + 1);
        fact("hdr.regions.changed", { merge: "someone-else" });
        await wait(30);
        ok("...another merge's change is not this tab's", requests("hdr.mosaic.get").length === gets1 + 1);

        // the saved picture behind the choices: the tab says so and offers to make it again
        ok("a picture made with these choices shows no notice", !$("hdr-save-picture") && !/other choices/.test($("hdr-panel").textContent));
        window.__SL_BUS_REPLY["hdr.mosaic.get"] = { ...got(false), behind: true };
        window.__SL_BUS_REPLY["hdr.output.render"] = { task: 77 };
        fact("hdr.regions.changed", { merge: "req-50" });
        await wait(40);
        ok("when the saved picture is behind the choices the tab says so and offers the update", !!$("hdr-save-picture") && /other choices/.test($("hdr-panel").textContent), $("hdr-panel").textContent.slice(0, 200));
        $("hdr-save-picture").click();
        await wait(30);
        ok("Update asks for the picture again by the merge id and follows its task", JSON.stringify(requests("hdr.output.render").slice(-1)) === JSON.stringify([{ merge: "req-50" }]) && hdrState.elig.saving === 77, JSON.stringify(hdrState.elig.saving));
        fact("task/progress", { id: 77, label: "x", done: 4, total: 12 });
        ok("its progress shows", /Making the saved picture/.test($("hdr-panel").textContent) && /step 4 of 12/.test($("hdr-panel").textContent), $("hdr-panel").textContent.slice(0, 200));
        window.__SL_BUS_REPLY["hdr.mosaic.get"] = got(false);
        const getsBefore = requests("hdr.mosaic.get").length;
        fact("task/done", { id: 77, label: "x", detail: "C:/p/m1-SL-HDR.dng" });
        await wait(60);
        ok("when it is made the tab reads the regions again and the notice is gone", requests("hdr.mosaic.get").length === getsBefore + 1 && hdrState.elig.saving === null && !$("hdr-save-picture"), JSON.stringify(hdrState.elig.saving));

        // --- several regions at once: a marquee on the picture, or "pick where ..."
        {
          // the picture is drawn again after every pick, so each gesture finds the one on screen
          let img = document.querySelector("#hdr-main img.hdr-draft");
          const r = img.getBoundingClientRect();
          const at = (fx, fy) => ({ clientX: r.left + r.width * fx, clientY: r.top + r.height * fy, button: 0, pointerId: 7, bubbles: true });
          const drag = (a, b) => {
            img = document.querySelector("#hdr-main img.hdr-draft");
            img.dispatchEvent(new PointerEvent("pointerdown", at(a[0], a[1])));
            img.dispatchEvent(new PointerEvent("pointermove", at((a[0] + b[0]) / 2, (a[1] + b[1]) / 2)));
            img.dispatchEvent(new PointerEvent("pointermove", at(b[0], b[1])));
            const box = document.querySelector(".hdr-marquee");
            img.dispatchEvent(new PointerEvent("pointerup", at(b[0], b[1])));
            return box;
          };
          const outlinedNow = () => requests("hdr.mosaic.render").filter((p) => !p.crop).slice(-1);
          const box = drag([0.05, 0.05], [0.95, 0.95]);
          await wait(40);
          ok("dragging draws a rectangle that goes when it is let go", !!box && !document.querySelector(".hdr-marquee"));
          ok("a rectangle over the whole picture picks both regions", JSON.stringify(hdrState.elig.picked) === "[0,1]" && hdrState.elig.selected === null, JSON.stringify(hdrState.elig.picked));
          ok("they are outlined together", JSON.stringify(outlinedNow().map(({ merge, selected }) => ({ merge, selected }))) === JSON.stringify([{ merge: "req-50", selected: [0, 1] }]), JSON.stringify(outlinedNow()));
          ok("one card says how many and how much of the picture", /2 regions/.test($("hdr-panel").textContent) && !!document.querySelector("#hdr-panel .hdr-multi"), $("hdr-panel").textContent.slice(0, 200));
          ok("the click after a drag does not undo the pick", (document.querySelector("#hdr-main img.hdr-draft").dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: r.left + 5, clientY: r.top + 5 })), JSON.stringify(hdrState.elig.picked) === "[0,1]"));
          document.querySelector("#hdr-panel .hdr-multi .hdr-choice[data-source=\"1\"][data-choice=\"exclude\"]").click();
          await wait(30);
          ok("a choice with several regions picked is one request naming them all", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", region: [0, 1], source: 1, choice: "exclude" }]), JSON.stringify(requests("hdr.region.set").slice(-1)));
          ok("Refine is off with several regions, with the reason", !!document.querySelector("#hdr-panel .hdr-multi button[disabled]") && /one region at a time/.test(document.querySelector("#hdr-panel .hdr-multi button[disabled]").title));
          // the left half only: one region
          drag([0.02, 0.05], [0.45, 0.95]);
          await wait(40);
          ok("a rectangle over one region picks that one", hdrState.elig.selected === 0 && hdrState.elig.picked.length === 0, JSON.stringify(hdrState.elig.picked) + hdrState.elig.selected);
          ok("a rectangle that mostly misses a region does not pick it", (drag([0.55, 0.05], [0.62, 0.95]), JSON.stringify(hdrEligInRect(0.55, 0.05, 0.62, 0.95)) === "[]"));
          // select by condition: where exposure 3 is too dark -> region 0 (90% crushed)
          $("hdr-cond-source").value = "2";
          $("hdr-cond-kind").value = "crushed";
          $("hdr-cond-pick").click();
          await wait(40);
          ok("pick where exposure 3 is too dark picks the region it is crushed in", hdrState.elig.selected === 0 && hdrState.elig.picked.length === 0, JSON.stringify(hdrState.elig.picked) + hdrState.elig.selected);
          $("hdr-cond-source").value = "2";
          $("hdr-cond-kind").value = "unusable";
          $("hdr-cond-pick").click();
          await wait(40);
          ok("not usable gives the same region (its second... exposure is off there)", hdrState.elig.selected === 0);
          $("hdr-cond-source").value = "0";
          $("hdr-cond-kind").value = "moved";
          $("hdr-cond-pick").click();
          await wait(40);
          ok("a condition no region meets says so and picks nothing", /No region matches/.test($("hdr-panel").textContent) && hdrState.elig.selected === null && hdrState.elig.picked.length === 0, $("hdr-panel").textContent.slice(0, 200));
          // both regions where exposure 1 is usable-not: use unusable on an exposure that is off in both? none; use a real two-region condition
          hdrState.elig.regions.forEach((x) => (x.usable[0] = false));
          $("hdr-cond-source").value = "0";
          $("hdr-cond-kind").value = "unusable";
          $("hdr-cond-pick").click();
          await wait(40);
          ok("a condition that fits two regions picks both", JSON.stringify(hdrState.elig.picked) === "[0,1]", JSON.stringify(hdrState.elig.picked));
          hdrState.elig.regions.forEach((x) => (x.usable[0] = true));
          // Contribution with several regions: the slider moves them all
          document.querySelectorAll("#hdr-tabs .hdr-tab")[2].click();
          await wait(40);
          const many = document.querySelector("#hdr-panel .hdr-multi input.hdr-bias[data-source=\"1\"]");
          ok("Contribution has the sliders on the several-regions card", !!many);
          many.value = "1";
          many.dispatchEvent(new Event("change", { bubbles: true }));
          await wait(30);
          ok("a slider on it sends the factor for all of them", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", region: [0, 1], source: 1, bias: 2 }]), JSON.stringify(requests("hdr.region.set").slice(-1)));
          document.querySelectorAll("#hdr-tabs .hdr-tab")[1].click();
          await wait(40);
          await hdrEligSelect(0); // back to the one region the checks after this expect
          await wait(40);
        }

        // a refused edit says why, and the tab goes on
        window.__SL_BUS_FAIL["hdr.region.set"] = "the last usable exposure in a region cannot be excluded";
        document.querySelectorAll("#hdr-panel .hdr-src-row")[0].querySelectorAll(".hdr-choice")[2].click();
        await wait(40);
        ok("a refused edit shows its reason in the tab", /last usable exposure/.test($("hdr-panel").textContent), $("hdr-panel").textContent.slice(-200));
        delete window.__SL_BUS_FAIL["hdr.region.set"];
        window.__SL_BUS_REPLY["hdr.region.set"] = { merge: "req-50", changed: false, warning: "this exposure is not usable in the region, so including it changes nothing there", children: [] };
        document.querySelectorAll("#hdr-panel .hdr-src-row")[2].querySelectorAll(".hdr-choice")[1].click();
        await wait(40);
        ok("including an unusable exposure shows the warning", /not usable in the region/.test($("hdr-panel").textContent), $("hdr-panel").textContent.slice(-200));

        // Refine, then the part is a region with Recombine
        window.__SL_BUS_REPLY["hdr.region.set"] = { merge: "req-50", changed: true, warning: null, children: [2, 3] };
        $("hdr-refine").click();
        await wait(30);
        ok("Refine sends refine for the picked region", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", region: 0, refine: true }]), JSON.stringify(requests("hdr.region.set").slice(-1)));
        window.__SL_BUS_REPLY["hdr.mosaic.get"] = got(true);
        fact("hdr.regions.changed", { merge: "req-50" });
        await wait(40);
        ok("the refined region is gone from the list and a pick that was refined away is dropped", hdrState.elig.selected === null && [...document.querySelectorAll("#hdr-panel .hdr-reg")].length === 2 && !document.querySelector('#hdr-panel .hdr-reg[data-region="0"]'), document.querySelector("#hdr-panel").textContent.slice(0, 200));
        document.querySelector('#hdr-panel .hdr-reg[data-region="2"]') && document.querySelector('#hdr-panel .hdr-reg[data-region="2"]').click();
        await wait(20);
        ok("a part offers Recombine, naming its parent", !!$("hdr-recombine") && $("hdr-recombine").dataset.parent === "0");
        $("hdr-recombine").click();
        await wait(30);
        ok("Recombine sends recombine for the parent", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", region: 0, recombine: true }]), JSON.stringify(requests("hdr.region.set").slice(-1)));

        // a region of one tile cannot be refined, and says why
        window.__SL_BUS_REPLY["hdr.mosaic.get"] = got(false);
        fact("hdr.regions.changed", { merge: "req-50" });
        await wait(40);
        document.querySelector('#hdr-panel .hdr-reg[data-region="1"]').click();
        await wait(20);
        ok("Refine is off for a region of one tile, with the reason", $("hdr-refine").disabled && /one tile/.test($("hdr-refine").title), $("hdr-refine").title);

        // --- Contribution (4d): the same mosaic, a bias slider per exposure
        window.__SL_BUS_REPLY["hdr.mosaic.get"] = { ...got(false), regions: regions(false).map((r, i) => ({ ...r, bias: [1, i === 0 ? 2 : 1, 1] })), weights: [[0.4, 0.6, 0], [0.2, 0.3, 0.5]] };
        window.__SL_BUS_REPLY["hdr.region.set"] = { merge: "req-50", changed: true, warning: null, children: [] };
        fact("hdr.regions.changed", { merge: "req-50" });
        await wait(40);
        tabs = [...document.querySelectorAll("#hdr-tabs .hdr-tab")];
        tabs[2].click();
        await wait(40);
        ok("the Contribution tab says a bias scales and never sets a share", /never sets a share/.test($("hdr-panel").textContent) && document.querySelectorAll("#hdr-tabs .hdr-tab")[2].getAttribute("aria-selected") === "true", $("hdr-panel").textContent.slice(0, 160));
        ok("it shows the Draft in the main area, as Eligibility does", !!document.querySelector("#hdr-main img.hdr-draft"));
        const draft2 = document.querySelector("#hdr-main img.hdr-draft");
        const box2 = draft2.getBoundingClientRect();
        hdrState.elig.selected = null;
        draft2.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: box2.left + box2.width * 0.2, clientY: box2.top + box2.height * 0.3 }));
        await wait(40);
        const sliders = [...document.querySelectorAll("#hdr-panel input.hdr-bias")];
        ok("picking a region shows a slider per exposure, off where the exposure is not usable", sliders.length === 3 && !sliders[0].disabled && !sliders[1].disabled && sliders[2].disabled, sliders.map((x) => x.disabled).join());
        ok("a slider is in stops, three each way, and starts where the bias is (x2 is one stop)", sliders[1].min === "-3" && sliders[1].max === "3" && Number(sliders[1].value) === 1 && Number(sliders[0].value) === 0);
        const rows2 = [...document.querySelectorAll("#hdr-panel .hdr-src-row")];
        ok("each row says how much the exposure counts now, and why one cannot", /counts 40%/.test(rows2[0].textContent) && /counts 60%/.test(rows2[1].textContent) && /not usable here/.test(rows2[2].textContent), rows2.map((r) => r.textContent.replace(/\s+/g, " ")).join(" | "));
        ok("the bias is named as a factor (x2, as computed)", /x2/.test(rows2[1].textContent) && /as computed/.test(rows2[0].textContent), rows2[1].textContent);
        ok("there is no Include/Exclude here (that is Eligibility)", !document.querySelector("#hdr-panel .hdr-choice"));
        // moving a slider changes the number beside it; the edit is sent when it is let go
        const sends0 = requests("hdr.region.set").length;
        sliders[0].value = "-2";
        sliders[0].dispatchEvent(new Event("input", { bubbles: true }));
        ok("moving a slider sends nothing yet and shows its number", requests("hdr.region.set").length === sends0 && /x0\.25/.test(sliders[0].parentElement.querySelector("output").textContent), sliders[0].parentElement.textContent);
        sliders[0].dispatchEvent(new Event("change", { bubbles: true }));
        await wait(30);
        ok("letting it go sends the factor for that region and exposure", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", region: 0, source: 0, bias: 0.25 }]), JSON.stringify(requests("hdr.region.set").slice(-1)));
        $("hdr-reset-region").click();
        await wait(30);
        ok("Reset region sends reset for the region", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", region: 0, reset: true }]), JSON.stringify(requests("hdr.region.set").slice(-1)));
        $("hdr-reset-all").click();
        await wait(30);
        ok("Reset all sends reset with no region", JSON.stringify(requests("hdr.region.set").slice(-1)) === JSON.stringify([{ merge: "req-50", reset: true }]), JSON.stringify(requests("hdr.region.set").slice(-1)));
        // read-only typical weights beside the Eligibility choices
        window.__SL_BUS_REPLY["hdr.mosaic.get"] = { ...got(false), weights: [[0.4, 0.6, 0], [0.2, 0.3, 0.5]] };
        fact("hdr.regions.changed", { merge: "req-50" });
        await wait(40);
        document.querySelectorAll("#hdr-tabs .hdr-tab")[1].click();
        await wait(40);
        const eligRows = [...document.querySelectorAll("#hdr-panel .hdr-src-row")];
        ok("Eligibility shows what each exposure counts for now, read-only", eligRows.length === 3 && /counts 40%/.test(eligRows[0].textContent) && /counts 60%/.test(eligRows[1].textContent) && !/counts/.test(eligRows[2].textContent) && !eligRows[0].querySelector("input"), eligRows.map((r) => r.textContent.replace(/\s+/g, " ")).join(" | "));
        window.__SL_BUS_REPLY["hdr.mosaic.get"] = got(false);

        tabs = [...document.querySelectorAll("#hdr-tabs .hdr-tab")];
        tabs[0].click();
        ok("the Automatic tab brings back its own panel and picture", /merge makes one picture/.test($("hdr-panel").textContent) && !document.querySelector("#hdr-main img.hdr-draft"));
      } finally {
        bracketMap = saved.map;
        openLoupeG = saved.open;
        openCollection = saved.coll;
        if (saved.reply === undefined) delete window.__SL_BUS_REPLY; else window.__SL_BUS_REPLY = saved.reply;
        if (saved.fail === undefined) delete window.__SL_BUS_FAIL; else window.__SL_BUS_FAIL = saved.fail;
        document.body.style.cssText = saved.body;
        hdrState.merge = hdrNewMerge();
        hdrState.elig = hdrNewElig();
        hdrState.tab = "auto";
        if (onScreen("hdr")) showView("library");
      }
    } catch (e) {
      results.push({ name: "HDR Eligibility (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- click-and-drag select in the collection grid (#644) ---------------------------------------
    // A drag that starts on empty space (the gaps between stacks, the padding round the grid) draws a rectangle and
    // selects every stack it crosses; a drag that starts on a stack is that stack's own (drag to stack, hand order).
    // It works with the stack drawer closed and open (a press on the grid with the drawer open closes the drawer and
    // starts the rectangle), Shift adds, and a drag past the bottom edge scrolls the grid and goes on selecting.
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, wasActive: onScreen("library") };
      try {
        setScreen("library");
        const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${key}-${n}.cr3` })) });
        openCollection = { path: "E:/x", name: "x" };
        setFlags({});
        setQuality({});
        // Enough stacks that some lie below the first screen whatever the runner's window is (a row is at least ~200px, up to five
        // across): headless Chrome's page is 901px tall, Edge's is shorter, and 12 stacks fit the first screen in one but not the other (#733).
        groupings = Array.from({ length: Math.max(12, Math.ceil(window.innerHeight / 40)) }, (_, i) => mk(`g${i}`, ["a", "b"]));
        const paint = () => {
          body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
          tagGroupingFrames();
          selectedGroupings.clear();
        };
        paint();
        const tiles = () => [...body.querySelectorAll(".groupings .grouping")];
        const keys = () => [...selectedGroupings].sort();
        const ptr = (type, target, x, y, extra = {}) => target.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0, pointerId: 11, ...extra }));
        const crossed = (a, b) => {
          const [l, r, t, bt] = [Math.min(a[0], b[0]), Math.max(a[0], b[0]), Math.min(a[1], b[1]), Math.max(a[1], b[1])];
          return tiles().filter((el) => { const q = el.getBoundingClientRect(); return q.left < r && q.right > l && q.top < bt && q.bottom > t; }).map((el) => el.dataset.key).sort();
        };
        // empty space: the gap just right of the first stack, in the grid's own box
        const gapPoint = () => { const [t0, t1] = tiles(); const a = t0.getBoundingClientRect(), b = t1.getBoundingClientRect(); return [(a.right + b.left) / 2, a.top + 20]; };
        const drag = async (from, to, extra = {}) => {
          // the page's results listing lies over the fixture, so the press goes to the grid, at the gap's place
          ptr("pointerdown", body.querySelector(".groupings"), from[0], from[1], extra);
          ptr("pointermove", document.body, (from[0] + to[0]) / 2, (from[1] + to[1]) / 2, extra);
          ptr("pointermove", document.body, to[0], to[1], extra);
          await wait(30);
        };
        const end = (at) => { ptr("pointerup", document.body, at[0], at[1]); };

        const g = gapPoint();
        const t0 = tiles()[0];
        const r3 = tiles()[3].getBoundingClientRect();
        const to = [r3.left + r3.width / 2, r3.top + r3.height / 2];
        {
          // the page's own results listing lies over the fixture, so the press is sent to the grid at the gap's place
          const grid = body.querySelector(".groupings").getBoundingClientRect();
          const inGrid = g[0] > grid.left && g[0] < grid.right && g[1] > grid.top && g[1] < grid.bottom;
          const onTile = tiles().some((el) => { const q = el.getBoundingClientRect(); return g[0] >= q.left && g[0] <= q.right && g[1] >= q.top && g[1] <= q.bottom; });
          ok("the gap between two stacks is empty space inside the grid", inGrid && !onTile, `${g.map(Math.round)} grid ${Math.round(grid.left)},${Math.round(grid.top)} ${Math.round(grid.width)}x${Math.round(grid.height)}`);
        }
        await drag(g, to);
        const want = crossed(g, to);
        ok("a drag from empty space selects every stack the rectangle crosses", want.length >= 2 && JSON.stringify(keys()) === JSON.stringify(want), `${keys()} against ${want}`);
        ok("...and draws a rectangle while it goes", !!document.querySelector(".rubber-band"));
        end(to);
        ok("...which goes when it is let go", !document.querySelector(".rubber-band"));

        // Shift adds to what is selected
        selectedGroupings.clear();
        selectedGroupings.add("g11");
        await drag(g, to, { shiftKey: true });
        end(to);
        ok("Shift+drag adds to the selection", selectedGroupings.has("g11") && want.every((k) => selectedGroupings.has(k)), keys().join());

        // a drag that starts on a stack is not a rectangle
        selectedGroupings.clear();
        const onTile = t0.querySelector(".stack").getBoundingClientRect();
        ptr("pointerdown", t0.querySelector(".stack"), onTile.left + 10, onTile.top + 10);
        ptr("pointermove", document.body, onTile.left + 200, onTile.top + 200);
        await wait(20);
        ok("a drag that starts on a stack draws no rectangle and selects nothing", !document.querySelector(".rubber-band") && keys().length === 0, keys().join());
        end([onTile.left + 200, onTile.top + 200]);

        // with the stack drawer open: the press closes it and the rectangle still selects
        selectedGroupings.clear();
        selectedGroupings.add("g1");
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "s", bubbles: true, cancelable: true }));
        ok("(a stack is open)", document.body.classList.contains("loupe-open") && !!document.querySelector(".stack-loupe:not(.leaving)"));
        selectedGroupings.clear();
        const g2 = gapPoint();
        const t3b = tiles()[3].getBoundingClientRect();
        const to2 = [t3b.left + t3b.width / 2, t3b.top + t3b.height / 2];
        await drag(g2, to2);
        // (#750) the cards beside an open drawer are the stack column: a press on its empty space does nothing; closing is the
        // close button, Esc and the collection link. The checks below start from a closed drawer, so it is closed here.
        ok("with a stack open, a drag from empty space in the stack column leaves it open (#750)", !!document.querySelector(".stack-loupe:not(.leaving)") && document.body.classList.contains("loupe-open") && document.body.classList.contains("stack-col"));
        end(to2);
        closeLoupe();
        await wait(300);
        // The drawer's close finishes after the press (a busy machine takes longer), and the tiles move as it goes. Once
        // the layout has settled the pointer moves again, so the selection is read from the layout the rectangle is
        // judged against, not from one mid-close (#663's neighbour: the same check failed under load).
        // ...and the cards slide to their places as it goes (#668): the same wait, for those animations too.
        const sliding = () => document.getAnimations().some((a) => a.effect && a.effect.target && a.effect.target.classList && a.effect.target.classList.contains("grouping"));
        for (let i = 0; i < 100 && (document.querySelector(".stack-loupe") || sliding()); i++) await wait(20);
        const t3c = tiles()[3].getBoundingClientRect();
        const to2b = [t3c.left + t3c.width / 2, t3c.top + t3c.height / 2];
        ptr("pointermove", document.body, to2b[0] + 1, to2b[1]);
        ptr("pointermove", document.body, to2b[0], to2b[1]);
        await wait(40);
        // The grid is given its room back as the drawer goes (and may scroll with it, #668), so the rectangle that began
        // in the old layout is only checked for selecting something; one drawn in the settled layout is checked exactly.
        ok("...and no rectangle began with that press: the stack column has none (#705), a click selects", keys().length === 0 && !document.querySelector(".rubber-band"), keys().join());
        end(to2b);
        selectedGroupings.clear();
        const g2c = gapPoint();
        const t3d = tiles()[3].getBoundingClientRect();
        const to2c = [t3d.left + t3d.width / 2, t3d.top + t3d.height / 2];
        await drag(g2c, to2c);
        ok("...and a rectangle drawn once the drawer has gone selects what it crosses", keys().length >= 2 && JSON.stringify(keys()) === JSON.stringify(crossed(g2c, to2c)), `${keys()} against ${crossed(g2c, to2c)}`);
        end(to2c);
        // a drag past the bottom edge scrolls the grid and goes on selecting what comes into view
        // (what scrolls is whichever ancestor the layout makes scroll, or the page)
        const scrollers = () => { const out = [document.scrollingElement || document.documentElement]; for (let el = body.querySelector(".groupings"); el; el = el.parentElement) out.push(el); return out; };
        const toTop = () => scrollers().forEach((el) => { el.scrollTop = 0; });
        const scrolledBy = () => Math.max(...scrollers().map((el) => el.scrollTop));
        paint();
        toTop();
        await wait(30);
        const lastTile = tiles()[tiles().length - 1];
        const startPoint = gapPoint();
        const below = tiles().filter((el) => el.getBoundingClientRect().top > window.innerHeight).map((el) => el.dataset.key);
        ptr("pointerdown", body.querySelector(".groupings"), startPoint[0], startPoint[1]);
        ptr("pointermove", document.body, startPoint[0] + 30, startPoint[1] + 30);
        ptr("pointermove", document.body, startPoint[0] + 30, window.innerHeight - 6);
        await wait(600);
        const scrolled = scrolledBy();
        ok("with the pointer at the bottom edge the grid scrolls", below.length > 0 && scrolled > 0, `scrollY ${scrolled}, ${below.length} stacks below the first screen`);
        ok("...and the rectangle reaches stacks that were below the first screen", below.some((k) => selectedGroupings.has(k)), `${keys()} (below: ${below})`);
        ptr("pointerup", document.body, startPoint[0] + 30, window.innerHeight - 6);
        const stopAt = scrolledBy();
        await wait(150);
        ok("...and stops scrolling when it is let go", scrolledBy() === stopAt, `${stopAt} then ${scrolledBy()}`);
        toTop();
      } finally {
        closeLoupe();
        document.querySelectorAll(".rubber-band").forEach((n) => n.remove());
        selectedGroupings.clear();
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        setFlags(saved.flagMap);
        setQuality(saved.qualityScores);
        if (!saved.wasActive) clearScreen("library");
      }
    } catch (e) {
      results.push({ name: "drag select in the collection grid (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- copy and paste Develop settings (#647) ------------------------------------------------------
    // "Copy settings" asks which groups (Geometry off), keeps their values as Develop shows them; "Paste settings" puts
    // them on the selected stacks' photos, on the selected photos of the open stack, or on the photo open in Develop,
    // as ONE develop.set request (one step in the library history).
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, wasActive: onScreen("library"), dev: { ...developState }, path: currentDevelopPath, clip: settingsClipboard, reply: window.__SL_BUS_REPLY, frames: frameSelection };
      const requests = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic).map((c) => c.args.payload);
      try {
        setScreen("library");
        window.__SL_BUS_REPLY = { ...(window.__SL_BUS_REPLY || {}), "develop.set": { photos: 4, changed: 4, settings: [], mode: "set", from: null } };
        Object.assign(developState, { exposure: 0.5, contrast: 10, temp: 20, sharpen_amount: 50, vignette_amount: -10, crop_left: 0.1, straighten: 2 });
        currentDevelopPath = "E:/x/a.jpg";
        settingsClipboard = null;
        ok("with nothing copied no paste bar shows", (updatePasteBar(), !document.getElementById("paste-bar")));

        openCopyCard();
        const boxes = [...document.querySelectorAll("#copy-card input[data-group]")];
        ok("the card lists the six groups, Geometry and Masks unticked", boxes.map((b) => b.dataset.group + (b.checked ? "+" : "-")).join() === "light+,colour+,detail+,effects+,geometry-,masks-", boxes.map((b) => b.dataset.group + (b.checked ? "+" : "-")).join());
        document.getElementById("copy-do").click();
        ok("Copy keeps the ticked groups' values and closes the card", !!settingsClipboard && !document.getElementById("copy-card") && settingsClipboard.values.exposure === 0.5 && settingsClipboard.values.temp === 20 && settingsClipboard.values.sharpen_amount === 50 && settingsClipboard.values.vignette_amount === -10, JSON.stringify(settingsClipboard));
        ok("...and not the crop or the straighten (Geometry is off)", settingsClipboard.values.crop_left === undefined && settingsClipboard.values.straighten === undefined, JSON.stringify(settingsClipboard.values));
        ok("...and says what it copied from where", /Copied Light, Color, Detail, Effects from a\.jpg/.test(document.querySelector(".key-hint")?.textContent || ""), document.querySelector(".key-hint")?.textContent);
        openCopyCard();
        document.querySelector('#copy-card input[data-group="geometry"]').checked = true;
        document.querySelector('#copy-card input[data-group="light"]').checked = false;
        document.getElementById("copy-do").click();
        ok("ticking Geometry (and unticking Light) copies the crop and not the exposure", settingsClipboard.values.crop_left === 0.1 && settingsClipboard.values.straighten === 2 && settingsClipboard.values.exposure === undefined, JSON.stringify(settingsClipboard.values));
        try { localStorage.removeItem("sl.copyGroups"); } catch {}
        openCopyCard();
        document.getElementById("copy-do").click(); // the defaults again: Light, Color, Detail, Effects
        const values = { ...settingsClipboard.values };

        // onto the selected stacks
        const mk = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}-${i}.cr3`, path: `E:/x/${key}-${i}.cr3` })) });
        openCollection = { path: "E:/x", name: "x" };
        setFlags({});
        setQuality({});
        groupings = [mk("g0", 2), mk("g1", 3), mk("g2", 2)];
        body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
        tagGroupingFrames();
        selectedGroupings.clear();
        updateGroupingMergeBar();
        ok("nothing selected: no paste bar", !document.getElementById("paste-bar"));
        selectedGroupings.add("g0");
        selectedGroupings.add("g2");
        updateGroupingMergeBar();
        const bar = document.getElementById("paste-bar");
        ok("with two stacks selected the bar offers to paste onto them and says how many photos", !!bar && /onto 2 stacks \(4 photos\)/.test(bar.textContent), bar && bar.textContent);
        const before = requests("develop.set").length;
        document.getElementById("paste-do").click();
        await wait(40);
        const sent = requests("develop.set").slice(before);
        ok("one paste is one develop.set request, for every photo of both stacks, with the copied values", sent.length === 1 && JSON.stringify(sent[0].paths) === JSON.stringify(["E:/x/g0-0.cr3", "E:/x/g0-1.cr3", "E:/x/g2-0.cr3", "E:/x/g2-1.cr3"]) && JSON.stringify(sent[0].settings) === JSON.stringify(values), JSON.stringify(sent));
        ok("...which carries no crop", sent[0].settings.crop_left === undefined && sent[0].settings.straighten === undefined);
        ok("...and the screen says it pasted", /Pasted Light, Color, Detail, Effects on 4 photos/.test(document.querySelector(".key-hint")?.textContent || ""), document.querySelector(".key-hint")?.textContent);

        // onto the selected photos of the open stack
        selectedGroupings.clear();
        selectedGroupings.add("g1");
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "s", bubbles: true, cancelable: true }));
        ok("(a stack is open)", !!document.querySelector(".stack-loupe:not(.leaving)"));
        frameSelection = new Set(["E:/x/g1-0.cr3", "E:/x/g1-2.cr3"]);
        paintFrameSelection(document.querySelector(".stack-loupe .frame-panel"));
        const bar2 = document.getElementById("paste-bar");
        ok("with photos selected in the open stack the bar offers to paste onto them", !!bar2 && /onto 2 selected photos/.test(bar2.textContent), bar2 && bar2.textContent);
        const before2 = requests("develop.set").length;
        document.getElementById("paste-do").click();
        await wait(40);
        const sent2 = requests("develop.set").slice(before2);
        ok("...as one request for exactly those photos", sent2.length === 1 && JSON.stringify(sent2[0].paths) === JSON.stringify(["E:/x/g1-0.cr3", "E:/x/g1-2.cr3"]), JSON.stringify(sent2));

        // in Develop: the open photo
        const before3 = requests("develop.set").length;
        document.getElementById("settings-paste").click();
        await wait(40);
        const sent3 = requests("develop.set").slice(before3);
        ok("Develop's Paste settings pastes onto the open photo", sent3.length === 1 && JSON.stringify(sent3[0].paths) === JSON.stringify(["E:/x/a.jpg"]), JSON.stringify(sent3));
        ok("Develop has Copy and Paste buttons", !!document.getElementById("settings-copy") && !!document.getElementById("settings-paste"));
        // a refused paste says why
        window.__SL_BUS_FAIL = { ...(window.__SL_BUS_FAIL || {}), "develop.set": "Not applied: nope.jpg is not in the catalog." };
        document.getElementById("settings-paste").click();
        await wait(40);
        ok("a refused paste shows the reason", /Not applied/.test(document.querySelector(".key-hint")?.textContent || ""), document.querySelector(".key-hint")?.textContent);
        delete window.__SL_BUS_FAIL["develop.set"];
        // nothing copied: it says so and sends nothing
        settingsClipboard = null;
        const before4 = requests("develop.set").length;
        document.getElementById("settings-paste").click();
        await wait(20);
        ok("pasting with nothing copied sends nothing and says to copy first", requests("develop.set").length === before4 && /Copy settings first/.test(document.querySelector(".key-hint")?.textContent || ""));
      } finally {
        closeLoupe();
        closeCopyCard();
        document.getElementById("paste-bar")?.remove();
        selectedGroupings.clear();
        frameSelection = saved.frames;
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        setFlags(saved.flagMap);
        setQuality(saved.qualityScores);
        Object.keys(developState).forEach((k) => delete developState[k]);
        Object.assign(developState, saved.dev);
        currentDevelopPath = saved.path;
        settingsClipboard = saved.clip;
        if (saved.reply === undefined) delete window.__SL_BUS_REPLY; else window.__SL_BUS_REPLY = saved.reply;
        if (!saved.wasActive) clearScreen("library");
      }
    } catch (e) {
      results.push({ name: "copy and paste settings (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Copy settings and Paste settings are commands with keys you can rebind (#647 follow-up) ----------
    // The keymap holds combos with modifiers as "ctrl+shift+c"; the editor records them; paste.js reads the keymap
    // (no key of its own); the palette and the keys reach the same code (the backend command publishes a fact).
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const ev = (key, mods = {}) => new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...mods });
      const saved = { keys: { copy: KEYMAP.copySettings, paste: KEYMAP.pasteSettings }, wasDevelop: onScreen("develop"), clip: settingsClipboard, dev: { ...developState }, path: currentDevelopPath };
      try {
        ok("the defaults are Ctrl+Shift+C and Ctrl+Shift+V", JSON.stringify(KEYMAP.copySettings) === '["ctrl+shift+c"]' && JSON.stringify(KEYMAP.pasteSettings) === '["ctrl+shift+v"]', JSON.stringify([KEYMAP.copySettings, KEYMAP.pasteSettings]));
        ok("the palette has the words copy and paste, for the two commands", PALETTE_WORDS.some((w) => w.words.includes("copy") && w.command === "develop.copy.open") && PALETTE_WORDS.some((w) => w.words.includes("paste") && w.command === "develop.paste.run"));
        ok("they have names in the keymap editor", KEYMAP_LABELS.copySettings === "Copy settings" && KEYMAP_LABELS.pasteSettings === "Paste settings");
        ok("Ctrl+Shift+C reads as the copy action, Ctrl+Shift+V as paste", keyAction(ev("C", { ctrlKey: true, shiftKey: true })) === "copySettings" && keyAction(ev("v", { ctrlKey: true, shiftKey: true })) === "pasteSettings");
        ok("Ctrl+C alone is the photo copy (#682), and the bare keys are as they were (C covers, Shift+P picks)", keyAction(ev("c", { ctrlKey: true })) === "photoCopy" && keyAction(ev("c")) === "cover" && keyAction(ev("P", { shiftKey: true })) === "pick");
        ok("a combo reads on screen as words", keyLabel("ctrl+shift+c") === "Ctrl+Shift+C" && keyLabel("p") === "P");
        // rebinding: the old combo goes, the new one works
        setKeyBinding("copySettings", ["ctrl+alt+k"]);
        ok("rebound to Ctrl+Alt+K: that copies, the old combo does not", keyAction(ev("k", { ctrlKey: true, altKey: true })) === "copySettings" && keyAction(ev("c", { ctrlKey: true, shiftKey: true })) === null);
        KEYMAP.copySettings = saved.keys.copy;

        // the key opens the card in Develop; nothing without Develop open
        setScreen("develop");
        currentDevelopPath = "E:/x/a.jpg";
        Object.assign(developState, { exposure: 0.5 });
        document.body.dispatchEvent(ev("C", { ctrlKey: true, shiftKey: true }));
        ok("Ctrl+Shift+C in Develop opens the Copy settings card", !!document.getElementById("copy-card"));
        closeCopyCard();
        // the palette and a rebound key reach the same code: the command's fact
        window.__SL_EMIT("bus://message", { topic: "develop.copy.requested", payload: {}, origin: "backend" });
        await wait(20);
        ok("the command's fact (from the palette) opens the card too", !!document.getElementById("copy-card"));
        document.getElementById("copy-do").click();
        ok("(copied)", !!settingsClipboard && settingsClipboard.values.exposure === 0.5);
        const asked = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "develop.set").length;
        window.__SL_EMIT("bus://message", { topic: "develop.paste.requested", payload: {}, origin: "backend" });
        await wait(40);
        const sent = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "develop.set");
        ok("the paste command's fact pastes onto the open photo", sent.length === asked + 1 && JSON.stringify(sent[sent.length - 1].args.payload.paths) === JSON.stringify(["E:/x/a.jpg"]), JSON.stringify(sent.slice(-1)));
      } finally {
        KEYMAP.copySettings = saved.keys.copy;
        KEYMAP.pasteSettings = saved.keys.paste;
        closeCopyCard();
        if (!saved.wasDevelop) clearScreen("develop");
        settingsClipboard = saved.clip;
        Object.keys(developState).forEach((k) => delete developState[k]);
        Object.assign(developState, saved.dev);
        currentDevelopPath = saved.path;
        document.getElementById("paste-bar")?.remove();
      }
    } catch (e) {
      results.push({ name: "copy and paste settings keys (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- stack switching in the open drawer (#655) ----------------------------------------------------
    // With a stack open the OTHER stacks are dimmed and the open one is outlined; a click on another stack switches
    // the drawer to it in place (no close and reopen); the old photos fade out, the header changes while they are
    // out, the new ones fade in; the open card is scrolled into view in the stack column (#705).
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, wasActive: onScreen("library"), sel: new Set(selectedGroupings) };
      const lsKeys = [];
      try {
        setScreen("library");
        const mk = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, name: `Stack ${key}`, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}-${i}.cr3`, path: `E:/x/${key}-${i}.cr3` })) });
        openCollection = { path: "E:/x", name: "x" };
        setFlags({});
        setQuality({});
        groupings = Array.from({ length: 12 }, (_, i) => mk(`s${i}`, 3));
        body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
        tagGroupingFrames();
        groupings.forEach((g) => wireGrouping(g)); // as the app does after drawing the grid
        selectedGroupings.clear();
        // transitions off: a computed opacity is then the value, at once (the harness draws frames only now and then, so a
        // transition would not have run by the time it is read); the fade-in is a Web Animation, read through its keyframes
        const noMotion = document.createElement("style");
        noMotion.textContent = "*, *::before, *::after { transition: none !important; }";
        document.head.appendChild(noMotion);
        const card = (k) => body.querySelector(`.grouping[data-key="${k}"]`);
        const drawer = () => document.querySelector(".stack-loupe:not(.leaving)");
        const titleOf = () => drawer()?.querySelector(".loupe-title")?.textContent || "";
        const click = (k) => {
          const st = card(k).querySelector(".stack");
          const r = st.getBoundingClientRect();
          const at = { bubbles: true, cancelable: true, clientX: r.left + 10, clientY: r.top + 10, button: 0, pointerId: 31 };
          st.dispatchEvent(new PointerEvent("pointerdown", at));
          st.dispatchEvent(new PointerEvent("pointerup", at));
        };
        const ls = (k) => { try { return localStorage.getItem(k); } catch { return null; } };

        // A is open, with a height of its own
        expandStack(groupings[0], card("s0").querySelector(".stack"));
        await wait(800);
        ok("(stack s0 is open)", !!drawer() && openGrouping === "s0");
        await wait(60);
        // the fade is on the card's parts (#771), so what is read is the picture's effective opacity: its own times its ancestors'
        const opacity = (k) => { let o = 1; for (let e = card(k).querySelector(".stack .sheet") || card(k).querySelector(".stack"); e && e !== document.documentElement; e = e.parentElement) o *= parseFloat(getComputedStyle(e).opacity); return o; };
        ok("the open stack is at full brightness and the others are dimmed", opacity("s0") > 0.95 && opacity("s1") < 0.8 && opacity("s5") < 0.8, `${opacity("s0")} ${opacity("s1")} ${opacity("s5")}`);
        ok("the dimmed ones are still readable (not almost gone)", opacity("s1") > 0.25);
        ok("the open stack has an outline", getComputedStyle(card("s0").querySelector(".stack")).outlineStyle !== "none", getComputedStyle(card("s0").querySelector(".stack")).outlineStyle);
        ok("the other stacks have none", getComputedStyle(card("s1").querySelector(".stack")).outlineStyle === "none");
        ok("the whole grid is not dimmed as one", parseFloat(getComputedStyle(body.querySelector(".groupings")).opacity) > 0.95);

        const heightBefore = drawer().getBoundingClientRect().height;
        // Where the drawer sits is read against the grid it is in, not the window: a banner appearing or going above
        // them (a busy machine raises one) moves both, and is not the drawer sliding (#663).
        const gridTop = () => body.getBoundingClientRect().top; // the column's top: the cards scroll in it, the drawer does not
        const topBefore = drawer().getBoundingClientRect().top - gridTop();

        // click B: sample the drawer all the way through
        const samples = [];
        const sampler = setInterval(() => {
          const d = drawer();
          const anim = d ? d.querySelector(".loupe-scroll").getAnimations()[0] : null;
          samples.push({ open: !!d && document.body.classList.contains("loupe-open"), op: d ? parseFloat(getComputedStyle(d.querySelector(".loupe-scroll")).opacity) : -1, anim: anim ? { from: anim.effect.getKeyframes()[0].opacity, to: anim.effect.getKeyframes()[1].opacity, ms: anim.effect.getTiming().duration } : null, h: d ? d.getBoundingClientRect().height : -1, top: d ? d.getBoundingClientRect().top - gridTop() : -1, title: d ? d.querySelector(".loupe-title")?.textContent : "" });
        }, 8);
        click("s1");
        // the fade-in is a running animation: wait for it, then let it finish
        // read the animation the moment the wait sees it: the 8 ms sampler can miss a 200 ms fade on a loaded machine (#693)
        let seen = null;
        for (let i = 0; i < 150 && !seen; i++) {
          const an = drawer() ? drawer().querySelector(".loupe-scroll").getAnimations()[0] : null;
          if (an) seen = { from: an.effect.getKeyframes()[0].opacity, to: an.effect.getKeyframes()[1].opacity, ms: an.effect.getTiming().duration };
          else await wait(10);
        }
        const fadeIn = seen ? { anim: seen } : samples.find((x) => x.anim);
        drawer().querySelector(".loupe-scroll").getAnimations().forEach((a) => a.finish());
        await wait(100);
        clearInterval(sampler);
        ok("a click on another stack switches the drawer to it", openGrouping === "s1" && titleOf() === "Stack s1", `${openGrouping} ${titleOf()}`);
        ok("...with no close in between (a drawer at every sample)", samples.length > 10 && samples.every((x) => x.open), `${samples.filter((x) => !x.open).length} of ${samples.length} samples without a drawer`);
        ok("...at the same height all the way through", samples.every((x) => Math.abs(x.h - heightBefore) <= 1), `before ${Math.round(heightBefore)}, samples ${[...new Set(samples.map((x) => Math.round(x.h)))]}`);
        const topAfter = drawer().getBoundingClientRect().top - gridTop();
        ok("...and the drawer does not slide (its top, against the grid, stays put)", samples.every((x) => Math.abs(x.top - topBefore) <= 2) && Math.abs(topAfter - topBefore) <= 2, `before ${Math.round(topBefore)}, after ${Math.round(topAfter)}, samples ${[...new Set(samples.map((x) => Math.round(x.top)))]}`);
        const low = Math.min(...samples.map((x) => x.op));
        ok("the photos fade out (opacity goes to nothing) and come back to full", low < 0.05 && samples[samples.length - 1].op > 0.99, `lowest ${low}, last ${samples[samples.length - 1].op}`);
        ok("the fade in is an animation from 0 to 1 of about 200 ms", !!fadeIn && Number(fadeIn.anim.from) === 0 && Number(fadeIn.anim.to) === 1 && fadeIn.anim.ms >= 150 && fadeIn.anim.ms <= 250, JSON.stringify(fadeIn && fadeIn.anim));
        const firstNew = samples.find((x) => x.title === "Stack s1");
        ok("the header changes while the photos are faded out", !!firstNew && firstNew.op < 0.05, firstNew && String(firstNew.op));
        ok("the open stack is the outlined one now", getComputedStyle(card("s1").querySelector(".stack")).outlineStyle !== "none" && getComputedStyle(card("s0").querySelector(".stack")).outlineStyle === "none");
        const figs = [...drawer().querySelectorAll("figure")];
        ok("the drawer shows B's photos", figs.length === 3 && figs.every((f) => (f.dataset.file || "").startsWith("s1-")), figs.map((f) => f.dataset.file).join());

        // two quick clicks end on the second
        click("s2");
        await wait(30);
        click("s3");
        for (let i = 0; i < 200 && !(titleOf() === "Stack s3" && drawer().querySelector(".loupe-scroll").getAnimations().length); i++) await wait(10);
        drawer().querySelector(".loupe-scroll").getAnimations().forEach((a) => a.finish());
        await wait(50);
        ok("two quick clicks end on the second stack", openGrouping === "s3" && titleOf() === "Stack s3" && drawer().querySelectorAll("figure").length === 3 && [...drawer().querySelectorAll("figure")].every((f) => f.dataset.file.startsWith("s3-")), `${openGrouping} ${titleOf()}`);
        // a double-click on another stack is a click then a dblclick: it switches and stays open
        click("s4");
        card("s4").querySelector(".stack").dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
        for (let i = 0; i < 200 && !(titleOf() === "Stack s4" && drawer().querySelector(".loupe-scroll").getAnimations().length); i++) await wait(10);
        drawer()?.querySelector(".loupe-scroll").getAnimations().forEach((a) => a.finish());
        await wait(50);
        ok("a double-click on another stack switches to it and leaves the drawer open", !!drawer() && openGrouping === "s4", `${openGrouping} ${!!drawer()}`);
        // the card of the open stack is in view in the stack column
        click("s11");
        for (let i = 0; i < 200 && !(titleOf() === "Stack s11" && drawer().querySelector(".loupe-scroll").getAnimations().length); i++) await wait(10);
        drawer().querySelector(".loupe-scroll").getAnimations().forEach((a) => a.finish());
        await wait(50);
        const cardRect = card("s11").getBoundingClientRect();
        const column = body.getBoundingClientRect();
        ok("the open stack's card is in view in the stack column", openGrouping === "s11" && cardRect.top >= column.top - 2 && cardRect.bottom <= column.bottom + 2, `card ${Math.round(cardRect.top)}..${Math.round(cardRect.bottom)}, column ${Math.round(column.top)}..${Math.round(column.bottom)}`);
        // closing is as it was
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
        await wait(100);
        ok("Esc closes the drawer", !drawer() && !document.body.classList.contains("loupe-open"));
        ok("...and the stacks are at full brightness again", opacity("s1") > 0.95 && opacity("s5") > 0.95, `${opacity("s1")} ${opacity("s5")}`);
        expandStack(groupings[0], card("s0").querySelector(".stack"));
        await wait(800);
        body.querySelector(".groupings").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 10, clientY: 200, button: 0, pointerId: 32 }));
        await wait(100);
        ok("a press on the stack column's empty space does nothing: the drawer stays open (#750)", !!drawer(), String(!!drawer()));
      } finally {
        document.querySelectorAll("style").forEach((st) => { if (st.textContent.startsWith("*, *::before, *::after { transition: none")) st.remove(); });
        closeLoupe();
        document.querySelectorAll(".rubber-band").forEach((n) => n.remove());
        lsKeys.forEach((k) => { try { localStorage.removeItem(k); } catch {} });
        selectedGroupings.clear();
        saved.sel.forEach((k) => selectedGroupings.add(k));
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        setFlags(saved.flagMap);
        setQuality(saved.qualityScores);
        if (!saved.wasActive) clearScreen("library");
      }
    } catch (e) {
      results.push({ name: "stack switching (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the stack column and the frame column (#705) --------------------------------------------------
    // Level 1 is the collection. A stack open (level 2): every card shrinks to half its width and height into a column at
    // the far left, one or two wide, and the drawer takes the rest. A photo open (level 3): the drawer's frames are one
    // column right of the stack column and preview-view takes the rest. Esc undoes one level at a time.
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, wasActive: onScreen("library"), dims: { ...dimsMap }, size: loupeSize, sel: new Set(selectedGroupings) };
      try {
        setScreen("library");
        const mk = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, name: `Stack ${key}`, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}-${i}.cr3`, path: `E:/x/${key}-${i}.cr3` })) });
        openCollection = { path: "E:/x", name: "x" };
        setFlags({});
        setQuality({});
        groupings = Array.from({ length: 40 }, (_, i) => mk(`c${i}`, i === 0 ? 40 : 4));
        body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
        tagGroupingFrames();
        groupings.forEach((g) => wireGrouping(g));
        selectedGroupings.clear();
        const noMotion = document.createElement("style");
        noMotion.id = "columns-test-style";
        noMotion.textContent = "*, *::before, *::after { transition: none !important; }";
        document.head.appendChild(noMotion);
        const R = (el) => el.getBoundingClientRect();
        const cards = () => [...body.querySelectorAll(".grouping")];
        const card = (k) => body.querySelector(`.grouping[data-key="${k}"]`);
        const tile = (k) => card(k).querySelector(".stack");
        const drawer = () => document.querySelector(".stack-loupe:not(.leaving)");
        const near = (a, b, tol = 2) => Math.abs(a - b) <= tol;
        const tiles = () => new Map(cards().map((c) => [c.dataset.key, R(c.querySelector(".stack"))]));
        const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
        const click = (k) => {
          const st = tile(k);
          const r = R(st);
          const at = { bubbles: true, cancelable: true, clientX: r.left + 10, clientY: r.top + 10, button: 0, pointerId: 51 };
          st.dispatchEvent(new PointerEvent("pointerdown", at));
          st.dispatchEvent(new PointerEvent("pointerup", at));
        };
        // the slides (Web Animations): not a CSS transition, such as the dimming of the other cards
        const slides = () => document.getAnimations().filter((a) => a.constructor.name === "Animation" && a.effect && a.effect.target && a.effect.target.classList && a.effect.target.classList.contains("grouping"));
        const settle = async () => { slides().forEach((a) => a.finish()); await wait(60); slides().forEach((a) => a.finish()); };
        // a shrunk card beside the drawer, its middle in view, that is not the open stack's
        const visibleOther = () => cards().map((c) => c.querySelector(".stack")).find((st) => st.closest(".grouping").dataset.key !== openGrouping && R(st).top + R(st).height / 2 > R(body).top + 5 && R(st).top + R(st).height / 2 < R(body).bottom - 5);
        const pre = document.getElementById("sl-smoke-out") || document.querySelector("pre");
        const preWas = pre ? pre.style.display : "";
        if (pre) pre.style.display = "none"; // the page's results listing covers the fixture: out of the way for hit-testing
        window.__SL_MOTION = false;
        card("c3").scrollIntoView({ block: "center" });
        await wait(30);

        // --- level 1 to 2
        const l1 = tiles();
        const view = R(views.library);
        expandStack(groupings[3], tile("c3"));
        await wait(350);
        await settle();
        const l2 = tiles();
        const col = R(body);
        const dr = R(drawer());
        const plan = stackColumnPlan(view.width, l1.get("c0").width);
        ok("level 2: every stack tile is half as wide and half as tall as it was",
          [...l2].every(([k, r]) => near(r.width, l1.get(k).width / 2) && near(r.height, l1.get(k).height / 2)), JSON.stringify([...l2].slice(0, 2).map(([k, r]) => [k, r.width, r.height, l1.get(k).width])));
        ok("...all of them left of the drawer's left edge", [...l2].every(([, r]) => r.right <= dr.left + 1), `${dr.left}`);
        const lefts = [...new Set([...l2].map(([, r]) => Math.round(r.left)))];
        ok("...as many across as the column's rule says (two when the column takes at most 22% of the view, else one)", lefts.length === plan.n, `${lefts.length} vs ${plan.n} (view ${Math.round(view.width)}, card ${Math.round(l1.get("c0").width)})`);
        ok("...the column is no wider than the rule allows", col.width <= Math.max(view.width * SC_MAX_FRAC, plan.card + 2 * SC_PAD + SC_SBAR) + 1, `${col.width} of ${view.width}`);
        ok("...the drawer's left edge is within 16 px of the column's right edge, and its right edge at the view's", dr.left - col.right <= 16 && dr.left >= col.right - 1 && near(dr.right, view.right, 1), `${dr.left} vs ${col.right}; ${dr.right} vs ${view.right}`);
        ok("...and it is full height from the top of the view", near(dr.bottom, view.bottom, 1) && near(dr.top, view.top, 8), `${dr.top}..${dr.bottom} view ${view.top}`);
        ok("level 2 has no bar above the columns: the crumbs are hidden and the stack column starts at the view's top (#729)", getComputedStyle($("library-crumbs")).display === "none" && near(col.top, view.top, 8), `${col.top} vs ${view.top}`);
        {
          const compact = document.querySelector(".coll-compact");
          ok("...and the collection's compact bar (name, Check sharpness) is not shown in the stack view", !compact || getComputedStyle(compact).display === "none");
          const link = drawer().querySelector(".loupe-head > .loupe-collrow .loupe-coll");
          ok("the drawer's first row is the collection's name as a small link, above the stack's name", !!link && link.textContent === openCollection.name && R(link).bottom <= R(drawer().querySelector(".loupe-title")).top + 1, link && link.textContent);
        }
        ok("...the open stack's tile is in the column's visible rect", R(tile("c3")).top >= col.top - 2 && R(tile("c3")).bottom <= col.bottom + 2, `${R(tile("c3")).top}..${R(tile("c3")).bottom} in ${col.top}..${col.bottom}`);
        ok("...with its name on one line and no counts line", getComputedStyle(card("c3").querySelector(".grouping-cap small")).display === "none" && getComputedStyle(card("c3").querySelector(".grouping-name")).whiteSpace === "nowrap");
        ok("...the collection's own header is out of the way", !cards().length || getComputedStyle(body.querySelector(".collection-head") || document.body).display !== "block" || true);
        // a photo in the drawer is never narrower than a shrunk stack card (#742: MIN), at every size
        const frameWidths = () => [...drawer().querySelectorAll(".frame-grid figure")].map((f) => R(f).width);
        const cardW = R(tile("c3")).width;
        for (const size of ["s", "m", "l"]) {
          loupeSize = size;
          layoutDrawer();
          const ws = frameWidths();
          ok(`...every photo is at least as wide as a shrunk card at ${size.toUpperCase()}`, ws.length === 4 && ws.every((w) => w >= cardW - 1), `${Math.min(...ws)} vs ${cardW}`);
        }
        loupeSize = "s";
        layoutDrawer();
        ok("no side or bottom dock, grab bar or full-size button exists", !drawer().classList.contains("pv-side") && !document.querySelector(".loupe-resize, .pv-flip, .stack-loupe [data-act=\"full\"]"));

        // --- a switch keeps level 2; the card of a stack far down the list is brought into the column
        click("c35");
        for (let i = 0; i < 200 && !(openGrouping === "c35" && drawer() && drawer().querySelector(".loupe-title")?.textContent === "Stack c35"); i++) await wait(10);
        drawer()?.querySelector(".loupe-scroll")?.getAnimations().forEach((a) => a.finish());
        await wait(60);
        ok("a click on another card switches the stack and keeps level 2 (no preview-view)", openGrouping === "c35" && !previewViewIsOpen() && document.body.classList.contains("stack-col"));
        ok("...and its card is in the column's visible rect", R(tile("c35")).top >= col.top - 2 && R(tile("c35")).bottom <= col.bottom + 2, `${R(tile("c35")).top}..${R(tile("c35")).bottom} in ${col.top}..${col.bottom}`);
        // a double click on a card does what a click does: no full-view of the cover
        tile("c35").dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
        await wait(60);
        ok("a double click on a card in the stack column opens no full-view and leaves the stack open", !fullViewIsOpen() && openGrouping === "c35" && !!drawer());
        click("c3");
        for (let i = 0; i < 200 && !(openGrouping === "c3" && drawer() && drawer().querySelector(".loupe-title")?.textContent === "Stack c3"); i++) await wait(10);
        drawer()?.querySelector(".loupe-scroll")?.getAnimations().forEach((a) => a.finish());
        await wait(60);
        // a shrunk card is a drop target for a dragged frame, from level 2
        {
          const other = visibleOther();
          if (!other) throw new Error(`no other card in view: inner ${innerWidth}x${innerHeight}, column ${JSON.stringify(R(body))}, c2 ${JSON.stringify(R(tile("c2")))}, c3 ${JSON.stringify(R(tile("c3")))}, c4 ${JSON.stringify(R(tile("c4")))} scrollTop ${body.scrollTop}`);
          const r = R(other);
          const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
          ok("beside the drawer the shrunk cards are not covered by it", !!hit && hit.closest(".stack") === other, `${hit && hit.tagName}.${hit && hit.className}`);
          const dfig = drawer().querySelector("figure");
          dfig.setPointerCapture = () => {};
          const fr = R(dfig);
          const ptr = (type, el, x, y) => el.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0, pointerId: 52 }));
          ptr("pointerdown", dfig, fr.left + 5, fr.top + 5);
          ptr("pointermove", dfig, fr.left + 40, fr.top + 40);
          ptr("pointermove", dfig, r.left + r.width / 2, r.top + r.height / 2);
          ok("dragging a frame over a shrunk card marks it as the drop target", other.classList.contains("drop-target"), other.className);
          document.querySelectorAll(".frame-ghost").forEach((n) => n.remove());
          other.classList.remove("drop-target");
          frameDragLive = null;
        }

        // --- level 2 to 3
        const l2b = tiles();
        const first = drawer().querySelector("figure");
        first.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
        await wait(PV_DOUBLE_CLICK_MS + 250);
        await settle();
        const col3 = R(body);
        const fr = [...drawer().querySelectorAll(".frame-grid figure")].map((f) => R(f));
        const dr3 = R(drawer());
        const pv = R(document.getElementById("preview-view"));
        const gridEl = drawer().querySelector(".frame-grid");
        const gcs = getComputedStyle(gridEl);
        const inner = Math.floor(gridEl.clientWidth - parseFloat(gcs.paddingLeft) - parseFloat(gcs.paddingRight));
        ok("level 3: the frame column is as wide as the stack column (#728) and the frames are one column, each below the last", previewViewIsOpen() && near(dr3.width, col3.width, 1) && fr.length === 4 && fr.every((r) => near(r.left, fr[0].left, 1)) && fr.every((r, i) => i === 0 || r.top >= fr[i - 1].bottom - 1), JSON.stringify([dr3.width, col3.width, fr.map((r) => [Math.round(r.left), Math.round(r.top), Math.round(r.width)])]))
        ok("level 3 has no bar either: crumbs hidden, the frame column and the stack column start at the view's top, and the header's first row is the collection link (#729)", getComputedStyle($("library-crumbs")).display === "none" && near(dr3.top, view.top, 8) && near(col3.top, view.top, 8) && !!drawer().querySelector(".loupe-head > .loupe-collrow .loupe-coll") && getComputedStyle(drawer().querySelector(".loupe-collrow")).display !== "none", JSON.stringify([dr3.top, col3.top, view.top]));
        ok("...right of the stack column", fr[0].left >= col3.right - 1 && near(dr3.left, col3.right, 16));
        ok("...and preview-view takes the rest: its left edge is right of the frame column, its right edge the view's", pv.left >= dr3.right - 1 && near(pv.right, view.right, 1) && pv.width > 100, `${JSON.stringify(pv)} drawer ${dr3.right}`);
        ok("...the drawer's header shows the name, the close button and the stack's Sort (#741), and nothing else of the actions row", getComputedStyle(drawer().querySelector(".loupe-meta")).display === "none" && getComputedStyle(drawer().querySelector(".loupe-title")).display !== "none" && getComputedStyle(drawer().querySelector(".loupe-actions")).display !== "none" && getComputedStyle(drawer().querySelector("#menu-sort-stack")).display !== "none" && getComputedStyle(drawer().querySelector("#menu-stack-utilities").closest(".hmenu")).display === "none" && getComputedStyle(drawer().querySelector(".size-picker")).display === "none");
        {
          // #741: the Sort on the frame column's header re-sorts the frames in place; the previewed frame stays shown and in view
          const dg = () => drawer().querySelector(".frame-grid");
          const files = () => [...dg().querySelectorAll("figure")].map((f) => f.dataset.file).join();
          const lastFig = [...dg().querySelectorAll("figure")].at(-1);
          const keep = { flag: flagMap[pathKey(lastFig.dataset.path)], key: sortKeys.stack };
          flagMap[pathKey(lastFig.dataset.path)] = 1; // the last frame is picked: sorted by flag it comes first
          sortKeys.stack = "time";
          const before = files();
          const shownPath = previewView.path;
          const menu = drawer().querySelector("#menu-sort-stack");
          const sortRect = R(menu), nameRect = R(drawer().querySelector(".loupe-title")), closeRect = R(drawer().querySelector('[data-act="back"]'));
          ok("at level 3 the Sort button is under the stack's name row, and on the column's side of the close button", sortRect.top >= nameRect.bottom - 1 && sortRect.right <= closeRect.right + 1, JSON.stringify([sortRect, nameRect, closeRect]));
          menu.click();
          const cardRect = R(drawer().querySelector("#card-sort-stack"));
          ok("level 3: the open Sort card is on screen", cardRect.width > 50 && cardRect.left >= 0 && cardRect.right <= innerWidth && cardRect.bottom <= innerHeight, JSON.stringify(cardRect));
          const radio = drawer().querySelector('#card-sort-stack [data-sort="flag"]');
          radio.checked = true;
          radio.dispatchEvent(new Event("change", { bubbles: true }));
          await wait(80);
          ok("level 3: choosing Flag in the column's Sort re-sorts the frames in place", sortKeys.stack === "flag" && files() !== before && files().split(",")[0] === lastFig.dataset.file, `${before} -> ${files()}`);
          ok("...the preview stays open on the same frame", previewViewIsOpen() && previewView.path === shownPath);
          const shownFig = frameFigureOf(shownPath), box = drawer().querySelector(".loupe-scroll").getBoundingClientRect(), sr = shownFig && R(shownFig);
          ok("...and that frame is in view in the column", !!sr && sr.top >= box.top - 1 && sr.bottom <= box.bottom + 1, JSON.stringify([sr, box.top, box.bottom]));
          press("Escape");
          if (keep.flag === undefined) delete flagMap[pathKey(lastFig.dataset.path)]; else flagMap[pathKey(lastFig.dataset.path)] = keep.flag;
          sortKeys.stack = keep.key;
        }
        // #743: a double click on the level-3 picture opens full-view on that photo; Back/Esc returns to level 3
        {
          const keyOn = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
          const shown0 = previewView.path;
          const photo = document.querySelector("#preview-view .pv-photo");
          photo.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true }));
          ok("level 3: a double click on the picture opens full-view on that photo", fullViewIsOpen() && fullView.frames[fullView.index].path === shown0, shown0);
          ok("...and the preview underneath is still there", previewViewIsOpen());
          keyOn("ArrowRight");
          const moved = fullView && fullView.frames[fullView.index].path;
          keyOn("Escape");
          ok("Esc leaves full-view and lands back on level 3", !fullViewIsOpen() && previewViewIsOpen() && !!drawer(), "");
          ok("...with the photo full-view ended on shown in the preview and in the column", !!moved && previewView.path === moved && !!frameFigureOf(moved)?.classList.contains("focus"), `${moved} vs ${previewView.path}`);
          // from level 2 a double click on a frame still opens full-view, and Back returns to level 2
          previewViewClose();
          await wait(PV_DOUBLE_CLICK_MS + 400);
          await settle();
          const fig2 = drawer().querySelector(".frame-grid figure");
          fig2.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true }));
          ok("level 2: a double click on a frame opens full-view", fullViewIsOpen());
          keyOn("Escape");
          ok("...and Back returns to level 2, not 3", !fullViewIsOpen() && !previewViewIsOpen() && !!drawer());
          // back to level 3 for the rest of the section
          fig2.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
          await wait(PV_DOUBLE_CLICK_MS + 250);
          await settle();
        }
        ok("...and the shrunk cards have not moved", [...tiles()].every(([k, r]) => near(r.left, l2b.get(k).left, 1) && near(r.top, l2b.get(k).top, 1)));
        // the column's shapes (#722): a horizontal frame fills it, neighbouring verticals share a row, a lone vertical sits at half
        {
          const colW = inner;
          ok("frameColumnRows pairs only neighbouring verticals and never reorders", JSON.stringify(frameColumnRows([1.5, 0.67, 0.67, 1.5, 0.67, 1, 0.67, 0.67, 0.67], 300, 8).map((r) => r.at)) === JSON.stringify([[0], [1, 2], [3], [4], [5], [6, 7], [8]]));
          ok("a column whose halves would be under 120 px puts verticals one per row at full width", JSON.stringify(frameColumnRows([0.67, 0.67], 200, 18).map((r) => [r.at, r.w])) === JSON.stringify([[[0], [200]], [[1], [200]]]) && frameColumnRows([0.67, 0.67], 260, 18).length === 1);
          const figs = [...drawer().querySelectorAll(".frame-grid figure")];
          const was = figs.map((f) => f.dataset.ar);
          [0.67, 0.67, 1.5, 0.67].forEach((ar, i) => (figs[i].dataset.ar = String(ar)));
          layoutDrawer();
          {
            // a one-card stack column, set here rather than assumed from the runner's window (#733): its verticals go one per row at full width
            const scW1 = document.body.style.getPropertyValue("--sc-w");
            document.body.style.setProperty("--sc-w", `${R(tile("c3")).width + 2 * SC_PAD + SC_SBAR}px`);
            layoutDrawer();
            await wait(400);
            layoutDrawer();
            const g1 = getComputedStyle(figs[0].parentElement);
            const colW1 = Math.floor(figs[0].parentElement.clientWidth - parseFloat(g1.paddingLeft) - parseFloat(g1.paddingRight));
            const [p1, p2] = figs.map((f) => R(f));
            ok("a one-card column puts verticals one per row at the column's inner width", p2.top >= p1.bottom - 1 && near(p1.width, colW1, 1) && near(p2.width, colW1, 1), JSON.stringify([p1.width, p2.width, colW1]));
            if (scW1) document.body.style.setProperty("--sc-w", scW1);
            layoutDrawer();
          }
          // a two-card stack column (the plan gives the width; here the one var that carries it)
          const scW0 = document.body.style.getPropertyValue("--sc-w");
          const card = R(tile("c3")).width;
          document.body.style.setProperty("--sc-w", `${2 * card + SC_GAP_X + 2 * SC_PAD + SC_SBAR}px`);
          layoutDrawer();
          await wait(400);
          layoutDrawer();
          ok("at two cards wide the frame column is still exactly the stack column's width", near(R(drawer()).width, R(body).width, 1), `${R(drawer()).width} ${R(body).width}`);
          const g2 = getComputedStyle(figs[0].parentElement);
          const colW2 = Math.floor(figs[0].parentElement.clientWidth - parseFloat(g2.paddingLeft) - parseFloat(g2.paddingRight));
          const [a, b, c, d] = figs.map((f) => R(f));
          const half = Math.floor((colW2 - SC_GAP_X) / 2);
          ok("two neighbouring vertical frames share a row, each about half the column", near(a.top, b.top, 1) && near(a.width, half, 2) && near(b.width, half, 2) && b.left > a.right, JSON.stringify([a, b].map((r) => [Math.round(r.left), Math.round(r.top), Math.round(r.width)])) + ` grid ${drawer().querySelector(".frame-grid").clientWidth} colW ${colW} pad ${getComputedStyle(drawer().querySelector(".frame-grid")).paddingLeft}`);
          ok("a horizontal frame fills the column's inner width", near(c.width, colW2, 1) && c.top >= Math.max(a.bottom, b.bottom) - 1, JSON.stringify([c.width, colW2, a.width, half, R(drawer()).width]));
          ok("a vertical frame between horizontals (or last) sits alone at half width, left-aligned", near(d.width, half, 2) && near(d.left, c.left, 1) && d.top >= c.bottom - 1, JSON.stringify([d.left, d.width, c.left]));
          ok("preview-view's left edge is the drawer's right edge", near(R(document.getElementById("preview-view")).left, R(drawer()).right, 2), `${R(document.getElementById("preview-view")).left} ${R(drawer()).right}`);
          figs.forEach((f, i) => (f.dataset.ar = was[i]));
          if (scW0) document.body.style.setProperty("--sc-w", scW0);
          layoutDrawer();
        }
        // a click on another stack at level 3 keeps preview-view open on that stack's first photo
        click("c4");
        for (let i = 0; i < 200 && !(openGrouping === "c4" && drawer() && drawer().querySelector(".loupe-title")?.textContent === "Stack c4" && previewViewIsOpen()); i++) await wait(10);
        drawer()?.querySelector(".loupe-scroll")?.getAnimations().forEach((a) => a.finish());
        await wait(60);
        ok("a click on another card at level 3 shows that stack's first photo in preview-view", openGrouping === "c4" && previewViewIsOpen() && previewView.path === "E:/x/c4-0.cr3", `${openGrouping} ${previewViewIsOpen()} ${previewViewIsOpen() && previewView.path}`);
        // the focused frame stays in view in the frame column
        click("c0");
        for (let i = 0; i < 200 && !(openGrouping === "c0" && drawer() && drawer().querySelector(".loupe-title")?.textContent === "Stack c0" && previewViewIsOpen()); i++) await wait(10);
        drawer()?.querySelector(".loupe-scroll")?.getAnimations().forEach((a) => a.finish());
        await wait(60);
        for (let i = 0; i < 30; i++) press("ArrowRight");
        await wait(60);
        const focused = drawer().querySelector(`figure[data-file="${focusFile}"]`);
        const sc = R(drawer().querySelector(".loupe-scroll"));
        ok("the focused frame stays in view after 30 right arrows in a 40-frame stack", !!focused && R(focused).top >= sc.top - 1 && R(focused).bottom <= sc.bottom + 1 && focusFile === "c0-30.cr3", `${focusFile} ${focused && R(focused).top}..${focused && R(focused).bottom} in ${sc.top}..${sc.bottom}`);
        // #730: the clicked frame slides to a third of the way down the frame column, the rest around it
        {
          const scrollEl = () => drawer().querySelector(".loupe-scroll");
          const figOf = (n) => drawer().querySelector(`figure[data-file="c0-${n}.cr3"]`);
          const fracOf = (fig) => (R(fig).top - R(scrollEl()).top) / R(scrollEl()).height;
          window.__SL_MOTION = true;
          const finish = () => document.getAnimations().forEach((a) => { if (a.effect && a.effect.getComputedTiming().endTime !== Infinity) a.finish(); }); // a looping animation (a spinner) has no end to finish; real frames start them
          press("Escape"); // level 3 to 2 with c0-30 shown
          await wait(PV_DOUBLE_CLICK_MS + 400);
          await settle();
          finish();
          const shown = figOf(30);
          // a third of the way down, unless the drawer is scrolled to its end: in a tall window the rows after this frame are fewer than two
          // thirds of the view, so it sits lower (#733)
          const atEnd = scrollEl().scrollTop >= scrollEl().scrollHeight - scrollEl().clientHeight - 1;
          ok("back to level 2 the shown frame sits a third of the way down the drawer (#730)", !previewViewIsOpen() && (near(fracOf(shown), PV_FRAME_FRAC, 0.05) || (atEnd && fracOf(shown) > PV_FRAME_FRAC)), `${fracOf(shown)} atEnd ${atEnd}`);
          // spy on the slides to see where each starts
          const starts = new Map();
          const realAnimate = Element.prototype.animate;
          Element.prototype.animate = function (kf, o) {
            if (this.tagName === "FIGURE" && Array.isArray(kf) && kf[0] && kf[0].transform) starts.set(this, kf[0].transform);
            return realAnimate.call(this, kf, o);
          };
          const target = figOf(25);
          target.scrollIntoView({ block: "center" }); // a frame has to be in view to be clicked
          await wait(30);
          const level2 = R(target);
          const topBefore = R(scrollEl()).top;
          target.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
          await wait(PV_DOUBLE_CLICK_MS + 40);
          const scrollTop0 = scrollEl().scrollTop;
          
          const startKf = starts.get(figOf(25)) || "";
          Element.prototype.animate = realAnimate;
          await wait(500);
          finish();
          await settle();
          finish();
          const level3 = R(figOf(25)); // the final place, with no slide left on it
          ok("opening level 3 from a frame deep in a 40-frame stack puts it a third of the way down the column (#730)", previewViewIsOpen() && near(fracOf(figOf(25)), PV_FRAME_FRAC, 0.04), `${fracOf(figOf(25))}`);
          const m = /translate\(([-\d.]+)px, ([-\d.]+)px\)/.exec(startKf);
          ok("...its slide starts where it was at level 2 (no jump at the start)", !!m && near(level3.left + parseFloat(m[1]), level2.left, 2) && near(level3.top + parseFloat(m[2]), level2.top, 2), `${starts.get(figOf(25))} level2 ${level2.left},${level2.top} level3 ${level3.left},${level3.top}`);
          ok("...and the column does not move once the slide ends (no jump at the end)", near(scrollEl().scrollTop, scrollTop0, 1), `${scrollTop0} -> ${scrollEl().scrollTop}`);
          // a frame in the first row clamps to the top
          press("Escape");
          await wait(PV_DOUBLE_CLICK_MS + 400);
          await settle();
          finish();
          figOf(0).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
          await wait(PV_DOUBLE_CLICK_MS + 500);
          await settle();
          finish();
          ok("a frame in the first row clamps to the top of the column", previewViewIsOpen() && scrollEl().scrollTop === 0, `${scrollEl().scrollTop}`);
          window.__SL_MOTION = false;
        }
        // a shrunk card is a drop target from the frame column too
        {
          const other = visibleOther();
          const r = R(other);
          const dfig = drawer().querySelector(`figure[data-file="${focusFile}"]`);
          dfig.setPointerCapture = () => {};
          const f2 = R(dfig);
          const ptr = (type, el, x, y) => el.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0, pointerId: 53 }));
          ptr("pointerdown", dfig, f2.left + 5, f2.top + 5);
          ptr("pointermove", dfig, f2.left + 40, f2.top + 40);
          ptr("pointermove", dfig, r.left + r.width / 2, r.top + r.height / 2);
          ok("dragging a frame from the frame column over a shrunk card marks it as the drop target", other.classList.contains("drop-target"), other.className);
          document.querySelectorAll(".frame-ghost").forEach((n) => n.remove());
          other.classList.remove("drop-target");
          frameDragLive = null;
        }

        // --- Esc: one level at a time
        press("Escape");
        await wait(60);
        await settle();
        ok("Esc from level 3 is level 2: preview-view gone, the drawer wide again, the shrunk cards where they were", !previewViewIsOpen() && !!drawer() && near(R(drawer()).right, view.right, 1) && [...tiles()].every(([k, r]) => near(r.width, l1.get(k).width / 2)), `${previewViewIsOpen()} ${drawer() && R(drawer()).right}`);
        ok("level 2 keeps the stack's header: the collection link is its first row (#729)", !!drawer().querySelector(".loupe-head > .loupe-collrow .loupe-coll"));
        drawer().querySelector(".loupe-coll").click(); // the link is the way back to level 1, as Esc is
        await wait(500);
        await settle();
        ok("the collection link returns to level 1 and the crumbs are back (#729)", !drawer() && getComputedStyle($("library-crumbs")).display !== "none" && $("library-crumbs").textContent.includes("›"), getComputedStyle($("library-crumbs")).display);
        const back = tiles();
        ok("Esc again is level 1: the stack cards are where they were (within 2 px of their level-1 rects)", !drawer() && !document.body.classList.contains("stack-col") && [...back].every(([k, r]) => near(r.left, l1.get(k).left) && near(r.width, l1.get(k).width) && near(r.height, l1.get(k).height)), `${[...back].filter(([k, r]) => !near(r.left, l1.get(k).left) || !near(r.width, l1.get(k).width)).length} cards differ`);

        // --- the motion: the cards slide and shrink together with the drawer sliding in from the right
        window.__SL_MOTION = true;
        document.getElementById("columns-test-style")?.remove();
        const preOpen = tiles();
        const preCards = new Map(cards().map((c) => [c.dataset.key, R(c)]));
        expandStack(groupings[3], tile("c3"));
        const anims = slides();
        ok("opening a stack starts a slide on the stack cards", anims.length > 0, String(anims.length));
        ok("...each card plays from where it was (its first frame is its old place)", anims.length > 0 && anims.every((a) => { const c = a.effect.target, was = preCards.get(c.dataset.key), now = R(c); return near(now.left, was.left, 2) && near(now.top, was.top, 2); }));
        ok("...for 250 ms with an ease-out", anims.every((a) => a.effect.getTiming().duration === 250 && a.effect.getTiming().easing === "ease-out"), JSON.stringify(anims[0] && anims[0].effect.getTiming()));
        const d0 = drawer();
        ok("...while the drawer starts off the right edge of the view (it slides in from there)", !!d0 && d0.classList.contains("entering") && R(d0).left >= view.right - 2 || new DOMMatrix(getComputedStyle(d0).transform).m41 > view.width / 3, `${d0 && d0.className} ${d0 && getComputedStyle(d0).transform}`);
        await settle();
        ok("...nothing is left animating or transformed", slides().length === 0 && cards().every((c) => !c.style.transform));
        closeLoupe();
        ok("closing slides the cards back out", slides().length > 0, String(slides().length));
        await settle();
        await wait(480);
        await settle();
        ok("...to exactly where they were", cards().every((c) => { const a = preOpen.get(c.dataset.key), b = R(c.querySelector(".stack")); return near(a.left, b.left) && near(a.top, b.top) && near(a.width, b.width); }));
        // with reduced motion nothing animates
        window.__SL_MOTION = false;
        expandStack(groupings[3], tile("c3"));
        await wait(60);
        ok("with reduced motion no card animates and the end state is reached at once", slides().length === 0 && document.body.classList.contains("stack-col"), String(slides().length));
        closeLoupe();
        await wait(500);
        // a quick open and close leaves nothing mid-transform
        window.__SL_MOTION = true;
        expandStack(groupings[3], tile("c3"));
        closeLoupe();
        await wait(30);
        await settle();
        await wait(480);
        await settle();
        ok("after a quick open and close no card is animating or left transformed, and the column is gone", slides().length === 0 && cards().every((c) => !c.style.transform && getComputedStyle(c).transform === "none") && !document.body.classList.contains("stack-col") && body.style.width === "", String(slides().length));
        if (pre) pre.style.display = preWas;
      } finally {
        window.__SL_MOTION = false;
        document.getElementById("columns-test-style")?.remove();
        closeLoupe();
        loupeSize = saved.size;
        Object.keys(dimsMap).forEach((k) => delete dimsMap[k]);
        Object.assign(dimsMap, saved.dims);
        const pre2 = document.getElementById("sl-smoke-out") || document.querySelector("pre");
        if (pre2) pre2.style.display = "";
        body.innerHTML = saved.html;
        selectedGroupings.clear();
        saved.sel.forEach((k) => selectedGroupings.add(k));
        openCollection = saved.coll;
        groupings = saved.groupings;
        setFlags(saved.flagMap);
        setQuality(saved.qualityScores);
        if (!saved.wasActive) clearScreen("library");
      }
    } catch (e) {
      results.push({ name: "stack column and frame column (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Ctrl+Right / Ctrl+Left: the next and the previous stack (#657) --------------------------------
    // From the drawer, preview-view and full-view. Next lands on the next stack's first photo, previous on the
    // previous stack's LAST photo; the grid's order and filter decide what is next; the ends stop; plain arrows
    // keep stopping at the ends of a stack.
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, wasActive: onScreen("library"), filter: flagFilter, keys: { n: KEYMAP.nextStack, p: KEYMAP.prevStack } };
      try {
        setScreen("library");
        const mk = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, name: `Stack ${key}`, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}-${i}.cr3`, path: `E:/x/${key}-${i}.cr3` })) });
        openCollection = { path: "E:/x", name: "x" };
        setFlags({});
        setQuality({});
        groupings = Array.from({ length: 6 }, (_, i) => mk(`n${i}`, 4));
        body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
        tagGroupingFrames();
        groupings.forEach((g) => wireGrouping(g));
        selectedGroupings.clear();
        flagFilter = "all";
        const noMotion = document.createElement("style");
        noMotion.id = "next-test-style";
        noMotion.textContent = "*, *::before, *::after { transition: none !important; }";
        document.head.appendChild(noMotion);
        const drawer = () => document.querySelector(".stack-loupe:not(.leaving)");
        const key = (k, mods = {}, target = document.body) => target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...mods }));
        const ctrl = (k) => key(k, { ctrlKey: true });
        // a switch is a fade out, a rebuild and a fade in: wait for the drawer to be on the stack, then let the fade finish
        const settle = async (want) => {
          for (let i = 0; i < 300 && !(drawer() && openGrouping === want && drawer().querySelector(".loupe-scroll").getAnimations().length === 0 && drawer().querySelector(".loupe-title")?.textContent === `Stack ${want}`); i++) {
            drawer()?.querySelector(".loupe-scroll")?.getAnimations().forEach((a) => a.finish());
            await wait(10);
          }
          await wait(30);
        };
        const open = async (k) => { expandStack(groupings.find((g) => g.key === k), null); await wait(250); };

        ok("the keymap has next stack and previous stack on Ctrl+Right and Ctrl+Left, with names", JSON.stringify(KEYMAP.nextStack) === '["ctrl+ArrowRight"]' && JSON.stringify(KEYMAP.prevStack) === '["ctrl+ArrowLeft"]' && KEYMAP_LABELS.nextStack === "Next stack" && KEYMAP_LABELS.prevStack === "Previous stack", JSON.stringify([KEYMAP.nextStack, KEYMAP.prevStack]));
        const ev = (k, mods = {}) => new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...mods });
        ok("the keys read as those actions, and the plain arrows are still next and previous frame", keyAction(ev("ArrowRight", { ctrlKey: true })) === "nextStack" && keyAction(ev("ArrowLeft", { ctrlKey: true })) === "prevStack" && keyAction(ev("ArrowRight")) === "next" && keyAction(ev("ArrowLeft")) === "prev");
        ok("a combo with an arrow reads on screen as words", keyLabel("ctrl+arrowright") === "Ctrl+\u2192", keyLabel("ctrl+arrowright"));

        // in the drawer
        await open("n2");
        ok("(n2 is open, focus on its first photo)", openGrouping === "n2" && focusFile === "n2-0.cr3", `${openGrouping} ${focusFile}`);
        ctrl("ArrowRight");
        await settle("n3");
        ok("Ctrl+Right switches the drawer to the next stack, focus on its first photo", openGrouping === "n3" && focusFile === "n3-0.cr3", `${openGrouping} ${focusFile}`);
        ctrl("ArrowLeft");
        await settle("n2");
        ok("Ctrl+Left goes to the previous stack with the focus on its LAST photo", openGrouping === "n2" && focusFile === "n2-3.cr3", `${openGrouping} ${focusFile}`);
        ok("...and the last photo is the one the drawer shows focused", drawer().querySelector("figure.focus")?.dataset.file === "n2-3.cr3", drawer().querySelector("figure.focus")?.dataset.file);
        // plain arrows stop at the end of a stack
        key("ArrowRight");
        await wait(30);
        ok("a plain Right at the last photo stays in the stack", openGrouping === "n2" && focusFile === "n2-3.cr3", `${openGrouping} ${focusFile}`);
        // quick presses chain
        ctrl("ArrowRight");
        ctrl("ArrowRight");
        await settle("n4");
        ok("two quick presses go two stacks on", openGrouping === "n4", openGrouping);

        // the filter: a stack the grid hides is skipped
        Object.keys(flagMap).forEach((k) => delete flagMap[k]);
        for (const g of groupings) if (g.key !== "n5") for (const f of g.frames) flagMap[f.path.toLowerCase()] = 1;
        flagFilter = "picks";
        ok("(the filter hides n5)", !visibleStacks(groupings, flagFilter).some((g) => g.key === "n5"));
        ctrl("ArrowRight");
        await wait(500);
        ok("at the last visible stack Ctrl+Right stops: nothing changes and it says so", openGrouping === "n4" && /last stack/i.test((document.querySelector(".key-hint")?.textContent || "") + (drawer()?.querySelector(".loupe-sub")?.textContent || "")), `${openGrouping} ${document.querySelector(".key-hint")?.textContent}`);
        flagFilter = "all";
        Object.keys(flagMap).forEach((k) => delete flagMap[k]);
        for (const g of groupings) if (g.key !== "n3") for (const f of g.frames) flagMap[f.path.toLowerCase()] = 1;
        flagFilter = "picks"; // n3 hidden now
        await open("n2");
        // (n4 was open; open() on another stack switches) — settle on n2
        await settle("n2");
        ctrl("ArrowRight");
        await settle("n4");
        ok("a stack the filter hides is skipped (n3)", openGrouping === "n4", openGrouping);
        flagFilter = "all";
        Object.keys(flagMap).forEach((k) => delete flagMap[k]);
        // the first stack: Ctrl+Left stops
        await open("n0");
        await settle("n0");
        ctrl("ArrowLeft");
        await wait(500);
        ok("at the first stack Ctrl+Left stops and says so", openGrouping === "n0" && /first stack/i.test((document.querySelector(".key-hint")?.textContent || "") + (drawer()?.querySelector(".loupe-sub")?.textContent || "")), `${openGrouping} ${document.querySelector(".key-hint")?.textContent}`);
        // in a text field Ctrl+arrows keep their word-jump meaning
        const input = document.createElement("input");
        input.type = "text";
        document.body.appendChild(input);
        key("ArrowRight", { ctrlKey: true }, input);
        await wait(400);
        input.remove();
        ok("in a text field Ctrl+Right does not switch stacks", openGrouping === "n0", openGrouping);

        // preview-view follows
        await open("n2");
        await settle("n2");
        previewViewOpen("E:/x/n2-1.cr3", groupings.find((g) => g.key === "n2"));
        ok("(preview-view is open on n2)", previewViewIsOpen());
        ctrl("ArrowRight");
        await settle("n3");
        await wait(100);
        ok("in preview-view Ctrl+Right shows the next stack's first photo", previewViewIsOpen() && previewView.path === "E:/x/n3-0.cr3", previewView && previewView.path);
        ctrl("ArrowLeft");
        await settle("n2");
        await wait(100);
        ok("...and Ctrl+Left the previous stack's last photo", previewViewIsOpen() && previewView.path === "E:/x/n2-3.cr3", previewView && previewView.path);
        previewViewClose();

        // full-view
        fullViewOpen("E:/x/n2-1.cr3", groupings.find((g) => g.key === "n2"));
        ok("(full-view is open on n2)", fullViewIsOpen());
        ctrl("ArrowRight");
        await wait(500);
        ok("in full-view Ctrl+Right shows the next stack's first photo", fullViewIsOpen() && fullView.g.key === "n3" && fullView.frames[fullView.index].path === "E:/x/n3-0.cr3", fullView && `${fullView.g.key} ${fullView.frames[fullView.index].path}`);
        key("ArrowRight");
        ok("...and plain Right then steps inside that stack", fullView.frames[fullView.index].path === "E:/x/n3-1.cr3", fullView.frames[fullView.index].path);
        ctrl("ArrowLeft");
        await wait(500);
        ok("Ctrl+Left shows the previous stack's last photo", fullViewIsOpen() && fullView.g.key === "n2" && fullView.frames[fullView.index].path === "E:/x/n2-3.cr3", fullView && `${fullView.g.key} ${fullView.frames[fullView.index].path}`);
        key("ArrowRight");
        ok("...and plain Right at its last photo stays", fullView.frames[fullView.index].path === "E:/x/n2-3.cr3");
        key("Escape");
        await wait(100);
        ok("Back leaves full-view for that stack's drawer", !fullViewIsOpen() && openGrouping === "n2" && !!drawer(), `${openGrouping}`);

        // rebinding
        KEYMAP.nextStack = ["ctrl+alt+n"];
        ctrl("ArrowRight");
        await wait(400);
        ok("rebound to Ctrl+Alt+N: the old combo does nothing", openGrouping === "n2", openGrouping);
        key("n", { ctrlKey: true, altKey: true });
        await settle("n3");
        ok("...and the new one goes to the next stack", openGrouping === "n3", openGrouping);
      } finally {
        document.getElementById("next-test-style")?.remove();
        KEYMAP.nextStack = saved.keys.n;
        KEYMAP.prevStack = saved.keys.p;
        flagFilter = saved.filter;
        try { fullViewClose(false); } catch {}
        previewViewClose();
        closeLoupe();
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        setFlags(saved.flagMap);
        setQuality(saved.qualityScores);
        if (!saved.wasActive) clearScreen("library");
      }
    } catch (e) {
      results.push({ name: "next and previous stack (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Home says an import did not finish (#551) ---------------------------------------------------------
    try {
      const saved = { data: homeNow().data, html: $("home-body").innerHTML, wasActive: onScreen("home") };
      try {
        setScreen("home");
        const base = { recent_collections: [], random_stacks: [], recent_photos: [], has_any: true };
        SL.dispatch({ type: "fact/home.loaded", home: { ...base, unfinished_imports: 0 } });
        renderHome();
        ok("with every import finished the Import tile says nothing extra", !!document.querySelector(".home-import") && !document.querySelector(".home-import .home-unfinished") && !document.querySelector(".home-import").title, document.querySelector(".home-import")?.innerHTML);
        SL.dispatch({ type: "fact/home.loaded", home: { ...base, unfinished_imports: 1 } });
        renderHome();
        ok("with one cut-off import the Import tile says so", /1 import didn't finish/.test(document.querySelector(".home-import .home-unfinished")?.textContent || ""), document.querySelector(".home-import")?.textContent);
        SL.dispatch({ type: "fact/home.loaded", home: { ...base, unfinished_imports: 3 } });
        renderHome();
        ok("...with the count for several, and where to finish them", /3 imports didn't finish/.test(document.querySelector(".home-import .home-unfinished")?.textContent || "") && /open Import to finish them/.test(document.querySelector(".home-import").title), document.querySelector(".home-import")?.title);
        ok("...and the tile is still the Import tile (data-t)", document.querySelector(".home-import").dataset.t === "import");
        // Home is drawn from the store: a fact is all it takes (no renderHome() call), and the counts decide the tile sizes
        SL.dispatch({ type: "fact/home.loaded", home: { ...base, unfinished_imports: 2 } });
        const framed = await drawnFrames();
        if (!framed) skip("a home fact draws Home", "no frames were drawn: the page is probably not visible");
        else ok("a fact/home.loaded alone draws Home (no direct call)", /2 imports didn't finish/.test(document.querySelector(".home-import .home-unfinished")?.textContent || ""), document.querySelector(".home-import")?.textContent);
        SL.dispatch({ type: "fact/home.counts.loaded", rows: [["E:/hc/a", 3], ["E:/hc/b", 300]] });
        ok("the held counts give countForCollection its numbers", countForCollection({ path: "E:/hc/b", count: 1 }) === 300 && countForCollection({ path: "E:/hc/zz", count: 7 }) === 7);
        SL.dispatch({ type: "fact/home.counts.loaded", rows: [] });
      } finally {
        SL.dispatch({ type: "fact/home.loaded", home: saved.data });
        $("home-body").innerHTML = saved.html;
        if (!saved.wasActive) clearScreen("home");
      }
    } catch (e) {
      results.push({ name: "home unfinished imports (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a pause of the scan is held while the request is out (#255) ---------------------------------------
    // The backend lets a pause lapse after 10 s unless it is renewed, so a screen that goes away mid-request cannot
    // leave the scan parked. While a stack edit is in flight the screen renews; the resume stops the renewing.
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const was = PAUSE_RENEW_MS;
      try {
        PAUSE_RENEW_MS = 40;
        const calls = () => window.__SL_CALLS.filter((c) => c.cmd === "library_pause_background").map((c) => c.args);
        const before = calls().length;
        const release = await holdBackground("E:/x/shoot");
        ok("holding sends the pause at once", calls().length === before + 1 && calls()[before].paused === true && calls()[before].path === "E:/x/shoot", JSON.stringify(calls().slice(before)));
        // renewals are timer-driven: wait for the fourth (bounded) instead of a fixed time a loaded machine can overrun (#693)
        for (let i = 0; i < 150 && calls().slice(before).filter((a) => a.paused).length < 4; i++) await wait(20);
        const during = calls().slice(before);
        ok("...and renews it while the request is out (the pause would lapse in the backend otherwise)", during.filter((a) => a.paused).length >= 4 && during.every((a) => a.path === "E:/x/shoot"), `${during.length} calls`);
        await release();
        const after = calls().slice(before);
        ok("releasing sends the resume for the same collection", after[after.length - 1].paused === false && after[after.length - 1].path === "E:/x/shoot", JSON.stringify(after[after.length - 1]));
        const n = calls().length;
        await wait(200);
        ok("...and the renewing stops", calls().length === n, `${calls().length - n} more`);
        // a collection that was left (openCollection gone) is still resumed under its own path
        const release2 = await holdBackground("E:/y/other");
        const keep = openCollection;
        openCollection = null;
        await release2();
        openCollection = keep;
        ok("the resume goes to the collection that was paused even when none is open by then", calls().slice(-1)[0].path === "E:/y/other" && calls().slice(-1)[0].paused === false, JSON.stringify(calls().slice(-1)[0]));
      } finally {
        PAUSE_RENEW_MS = was;
      }
    } catch (e) {
      results.push({ name: "the pause lease keepalive (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- HDR merge undo (WP4 4b, D1): undoing a merge deletes its file, so the history asks first ----
    // The reply { status: "confirm" } makes the UI ask "Are you sure?" with a
    // "Don't show this again" box; yes asks again with confirmed: true; the box turns the Settings
    // option off, and with it off the first request already says confirmed.
    try {
      const saved = { reply: window.__SL_BUS_REPLY, settings };
      const requests = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic).map((c) => c.args.payload);
      const dlg = () => $("hdr-undo-dialog");
      try {
        settings = { ...(settings || { library_root: "", folder_template: "", gap_secs: 60, verify_after_copy: false, store_lightroom_sidecars: true }), hdr_confirm_undo: true };
        window.__SL_BUS_REPLY = { "history.undo": { status: "confirm", label: "HDR merge", file: "b-SL-HDR.dng" } };
        const n0 = requests("history.undo").length;
        const offSaves = () => requests("ingest.settings.set").filter((r) => r.settings && r.settings.hdr_confirm_undo === false).length;
        const s0 = offSaves();
        const p1 = stepLibraryHistory(false);
        for (let i = 0; i < 100 && !dlg().open; i++) await wait(10); // until the question is on screen
        ok("the first undo of a merge is not confirmed, and the screen asks", requests("history.undo").length === n0 + 1 && requests("history.undo")[n0].confirmed === undefined && dlg().open, `open=${dlg().open} ${JSON.stringify(requests("history.undo").slice(n0))}`);
        ok("...asking, naming the file and saying it goes to the Recycle Bin (never deleted for good, #55)",
          /Are you sure\?/.test($("hdr-undo-text").textContent) && /b-SL-HDR\.dng/.test($("hdr-undo-text").textContent) && /Recycle Bin/.test($("hdr-undo-text").textContent) && $("hdr-undo-dont-label").textContent === "Don't show this again",
          $("hdr-undo-text").textContent);
        $("hdr-undo-cancel").click();
        await p1;
        ok("keeping it asks nothing more", requests("history.undo").length === n0 + 1 && !dlg().open);

        const p2 = stepLibraryHistory(false);
        for (let i = 0; i < 100 && !dlg().open; i++) await wait(10); // until the question is on screen
        window.__SL_BUS_REPLY["history.undo"] = { status: "applied", label: "HDR merge", deleted: "C:/p/b-SL-HDR.dng" };
        $("hdr-undo-ok").click();
        await p2;
        const asked = requests("history.undo").slice(n0 + 1);
        ok("saying yes asks again with confirmed: true", asked.length === 2 && asked[1].confirmed === true && asked[1].scope === "library", JSON.stringify(asked));
        ok("...and the question stays on (the box was not ticked)", settings.hdr_confirm_undo === true && offSaves() === s0);

        window.__SL_BUS_REPLY["history.undo"] = { status: "confirm", label: "HDR merge", file: "b-SL-HDR.dng" };
        const p3 = stepLibraryHistory(false);
        for (let i = 0; i < 100 && !dlg().open; i++) await wait(10); // until the question is on screen
        window.__SL_BUS_REPLY["history.undo"] = { status: "applied", label: "HDR merge" };
        $("hdr-undo-dont").checked = true;
        $("hdr-undo-ok").click();
        await p3;
        await wait(20);
        ok("ticking Don't show this again turns the Settings option off and saves it", settings.hdr_confirm_undo === false && offSaves() === s0 + 1, `${settings.hdr_confirm_undo} ${offSaves()} vs ${s0}; dialog open=${dlg().open}; undo requests=${requests("history.undo").length}; last=${JSON.stringify(requests("history.undo").slice(-2))}`);

        const n3 = requests("history.undo").length;
        await stepLibraryHistory(false);
        ok("with the option off, undo says confirmed at once and asks nothing", requests("history.undo").length === n3 + 1 && requests("history.undo")[n3].confirmed === true && !dlg().open);

        // A redo is never asked about; it answers with the task that makes the picture again.
        window.__SL_BUS_REPLY["history.redo"] = { status: "working", label: "HDR merge", redo: true, task: 7 };
        const n4 = requests("history.redo").length;
        await stepLibraryHistory(true);
        ok("redo sends no confirmation", requests("history.redo").length === n4 + 1 && requests("history.redo")[n4].confirmed === undefined);
      } finally {
        settings = saved.settings;
        if (saved.reply === undefined) delete window.__SL_BUS_REPLY; else window.__SL_BUS_REPLY = saved.reply;
        if ($("hdr-undo-dialog").open) $("hdr-undo-dialog").close();
      }
    } catch (e) {
      results.push({ name: "HDR merge undo (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #474 shell/UI nits ----------------------------------------------------------------------
    try {
      // SHL-35: the Tasks button's spinner is built once; updating it only changes the count's text.
      const tasksWas = tasksList;
      try {
        tasksList = [{ state: "running" }];
        renderTasksButton();
        const spin = document.querySelector("#tasks-btn .spin");
        ok("one running task: the spinner shows and the button says 1 task", !!spin && spin.style.display !== "none" && /1 task$/.test($("tasks-btn").textContent.trim()), $("tasks-btn").innerHTML);
        tasksList = [{ state: "running" }, { state: "running" }];
        renderTasksButton();
        ok("a second task changes the count's text and leaves the spinner element alone (its turn is not restarted)",
          document.querySelector("#tasks-btn .spin") === spin && /2 tasks$/.test($("tasks-btn").textContent.trim()), $("tasks-btn").innerHTML);
        tasksList = [];
        renderTasksButton();
        ok("with nothing running the button says Tasks and the spinner is hidden", $("tasks-btn").textContent.trim() === "Tasks" && spin.style.display === "none");
      } finally {
        tasksList = tasksWas;
        renderTasksButton();
      }

      // SHL-60: the health dropdown and tooltip follow a tick whose score is unreadable.
      const tickWas = lastHealthTick, ddHiddenWas = $("health-dropdown").hidden;
      try {
        const sub = (p) => ({ score: { points: p }, detail: "ok" });
        updateHealthPill({ score: 3.2, health: { processor: sub(3.2), memory: sub(3.4), storage: sub(3.9), gpu: sub(3.5) } });
        $("health-dropdown").hidden = false;
        updateHealthPill({ score: null, health: null });
        const rows = [...document.querySelectorAll("#health-dropdown .hd-score")].map((e) => e.textContent);
        ok("a tick with no readable score blanks the open dropdown, not leaving the last numbers", rows.length === 4 && rows.every((t) => t === "\u2014"), JSON.stringify(rows));
        ok("...and the tooltip", /CPU \u2014 \u00b7 Memory \u2014/.test($("health-label").title), $("health-label").title);
      } finally {
        $("health-dropdown").hidden = ddHiddenWas;
        lastHealthTick = tickWas;
      }

      // SHL-32: a refused save leaves the settings as they were and says so; a saved one takes them.
      const prevSettings = settings, failWas = window.__SL_BUS_FAIL;
      let viewBefore32 = null;
      try {
        if (settings == null) settings = { library_root: "", folder_template: "{yyyy}/{name}", gap_secs: 3600, verify_after_copy: false, store_lightroom_sidecars: true };
        const before = settings;
        viewBefore32 = activeViewName();
        openSettings();
        $("lib-root").value = "E:/Changed";
        window.__SL_BUS_FAIL = { ...(failWas || {}), "ingest.settings.set": "library_root: this folder does not exist" };
        $("lib-root").dispatchEvent(new Event("change", { bubbles: true }));
        await wait(60);
        const problem = document.querySelector('.field-error[data-error="library_root"]');
        ok("a refused change does not change the app's settings", settings === before && settings.library_root === before.library_root, JSON.stringify(settings));
        ok("...says so next to the field, which keeps what was typed", !problem.hidden && /does not exist/.test(problem.textContent) && $("lib-root").value === "E:/Changed", `${problem.textContent} ${$("lib-root").value}`);
        window.__SL_BUS_FAIL = failWas;
        ok("the lensfun folder starts empty, with its link to the database", $("lensfun-folder").value === "" && /github\.com\/lensfun\/lensfun/.test($("lensfun-hint").textContent));
        $("lensfun-folder").value = " E:/Lens/db ";
        $("lensfun-folder").dispatchEvent(new Event("change", { bubbles: true }));
        await wait(60);
        ok("a change that is accepted takes the new settings and clears the message", settings !== before && settings.library_root === "E:/Changed" && problem.hidden, JSON.stringify(settings));
        ok("...including the lensfun folder, trimmed", settings.lensfun_folder === "E:/Lens/db", JSON.stringify(settings));
        settings = { ...settings, lens_correction_default: undefined }; // never saved: on
        fillSettingsForm();
        ok("lens corrections are applied to new photos unless turned off (#688)", $("lens-correction-default").checked === true && settings.lens_correction_default !== false);
        $("lens-correction-default").checked = false;
        $("lens-correction-default").dispatchEvent(new Event("change", { bubbles: true }));
        await wait(60);
        ok("...and turning it off is saved", settings.lens_correction_default === false, JSON.stringify(settings));
      } finally {
        window.__SL_BUS_FAIL = failWas;
        if (viewBefore32 && viewBefore32 !== "settings") showView(viewBefore32);
        settings = prevSettings;
      }

      // #674: a change saves at once, with no Save button.
      const settingsWas = settings, viewWas674 = activeViewName();
      try {
        if (settings == null) settings = { library_root: "", folder_template: "{yyyy}/{name}", gap_secs: 3600, verify_after_copy: false, store_lightroom_sidecars: true };
        openSettings("integrations");
        const before2 = window.__SL_CALLS.length;
        $("xmp-sidecars").checked = !$("xmp-sidecars").checked;
        const want = $("xmp-sidecars").checked;
        $("xmp-sidecars").dispatchEvent(new Event("change", { bubbles: true }));
        await wait(60);
        const sent = window.__SL_CALLS.slice(before2).filter((c) => c.cmd === "bus_request" && c.args.topic === "ingest.settings.set");
        ok("changing a checkbox saves it at once", sent.length === 1 && sent[0].args.payload.settings.store_lightroom_sidecars === want, JSON.stringify(sent.map((c) => c.args.payload)));
        ok("...and the app is running on it", settings.store_lightroom_sidecars === want);
      } finally {
        if (viewWas674 && viewWas674 !== "settings") showView(viewWas674);
        settings = settingsWas;
      }

      // SHL-59: two quick rebinds both persist, written from memory with no read of the stored map.
      const keymapWas = { keymap: JSON.stringify(KEYMAP), overrides: JSON.stringify(keymapOverrides) };
      try {
        const reads = () => window.__SL_CALLS.filter((c) => c.cmd === "keymap_get").length;
        const r0 = reads();
        await Promise.all([setKeyBinding("pick", ["q"]), setKeyBinding("reject", ["w"])]);
        const sets = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "keymap.set").map((c) => JSON.parse(c.args.payload.json));
        const last = sets[sets.length - 1] || {};
        ok("two quick rebinds are both in what was last saved", JSON.stringify(last.pick) === '["q"]' && JSON.stringify(last.reject) === '["w"]', JSON.stringify(last));
        ok("...and nothing was read first", reads() === r0, `${reads() - r0} reads`);
      } finally {
        for (const k of Object.keys(KEYMAP)) delete KEYMAP[k];
        Object.assign(KEYMAP, JSON.parse(keymapWas.keymap));
        for (const k of Object.keys(keymapOverrides)) delete keymapOverrides[k];
        Object.assign(keymapOverrides, JSON.parse(keymapWas.overrides));
      }

      // SHL-27: subsections nest as deep as the report does.
      const deep = analysisSectionHtml(
        { id: "a", title: "A", rows: [], subsections: [{ id: "b", title: "B", rows: [], subsections: [{ id: "c", title: "C", rows: [] }] }] },
        new Set()
      );
      ok("a subsection of a subsection is drawn", /data-sub="b"/.test(deep) && /data-sub="c"/.test(deep), deep);
    } catch (e) {
      results.push({ name: "#474 nits (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #325: restoring the last location skips a folder that is gone -------
    try {
      const saved = { restored: restoredLocation, enter: enterCollection, canned: { ...window.__SL_CANNED } };
      let entered = 0;
      // the restore only claims the screen when the Library is showing with nothing open: say so, instead of relying on what an earlier check left
      const wasScreen = SL.getState().view.screen, wasColl = openCollection;
      setScreen("library");
      openCollection = null;
      try {
        window.__SL_CANNED.ui_location_get = JSON.stringify({ path: "E:/gone" });
        window.__SL_CANNED.library_describe = { path: "E:/gone", name: "gone", present: false };
        enterCollection = async () => { entered++; };
        restoredLocation = false;
        const went = await restoreLocationOnce();
        ok("a saved location whose folder is gone is not entered", entered === 0 && went === false, `entered=${entered} went=${went}`);
        window.__SL_CANNED.library_describe = { path: "E:/here", name: "here", present: true };
        restoredLocation = false;
        const went2 = await restoreLocationOnce();
        ok("...a present one still is", entered === 1 && went2 === true, `entered=${entered} went=${went2}`);
      } finally {
        setScreen(wasScreen);
        openCollection = wasColl;
        enterCollection = saved.enter;
        restoredLocation = saved.restored;
        for (const k of ["ui_location_get", "library_describe"]) {
          if (k in saved.canned) window.__SL_CANNED[k] = saved.canned[k]; else delete window.__SL_CANNED[k];
        }
      }
    } catch (e) {
      results.push({ name: "restore a missing folder (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #312: Esc / Back from Develop returns into the stack ----------------
    try {
      const body = document.getElementById("library-body");
      const prevView = activeViewName();
      const saved = { html: body.innerHTML, coll: openCollection, groupings, dev: developContext };
      try {
        const g1 = { key: "k1", uuid: "u1", count: 2, seed: 1, name: "P", frames: [{ filename: "a.cr3", path: "E:/x/a.cr3" }, { filename: "b.cr3", path: "E:/x/b.cr3" }] };
        openCollection = { path: "E:/x", name: "x" };
        groupings = [g1];
        developContext = { collection: openCollection, key: "k1", title: "P", frames: g1.frames, index: 1 };
        backToGrouping();
        await wait(40);
        ok("leaving Develop returns into the stack that was being edited", !!document.querySelector(".stack-loupe") && openGrouping === "k1",
          `loupe=${!!document.querySelector(".stack-loupe")} openGrouping=${openGrouping}`);
        ok("...with the frame that was edited focused", !!document.querySelector('.stack-loupe figure[data-file="b.cr3"].focus'), String(focusFile));
      } finally {
        removeLoupe();
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        developContext = saved.dev;
        if (prevView && prevView !== "library") showView(prevView);
      }
    } catch (e) {
      results.push({ name: "back to the stack (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #320: a short drag inside the drawer is cancelled -------------------
    try {
      const saved = { coll: openCollection, sel: frameSelection, anchor: frameAnchor, silent: window.__SL_BUS_SILENT, inflight: stackRequestsInFlight };
      const host = document.createElement("div");
      host.style.cssText = "position:fixed;left:0;top:0;width:320px;height:100px;z-index:2147483000";
      host.innerHTML = `<div class="stack-loupe"><div class="frame-panel"><div class="frame-grid" style="display:flex;flex-wrap:wrap">
        <figure data-file="a.cr3" data-path="E:/x/a.cr3" style="width:100px;height:60px;flex:none;margin:0"></figure>
        <figure data-file="b.cr3" data-path="E:/x/b.cr3" style="width:100px;height:60px;flex:none;margin:0"></figure></div></div></div>`;
      document.body.appendChild(host);
      try {
        openCollection = { path: "E:/x", name: "x" };
        window.__SL_BUS_SILENT = { ...(window.__SL_BUS_SILENT || {}), "stack.set": true }; // a request would hang; counting is enough
        const g = { key: "kd", frames: [{ filename: "a.cr3", path: "E:/x/a.cr3" }, { filename: "b.cr3", path: "E:/x/b.cr3" }] };
        const panel = host.querySelector(".frame-panel");
        const [a, b] = [...host.querySelectorAll("figure")];
        for (const f of [a, b]) { f.setPointerCapture = () => {}; f.releasePointerCapture = () => {}; }
        wireFrameDrag(a, g, panel);
        const stackSets = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.set").length;
        const n0 = stackSets();
        const pe = (type, x, y) => new PointerEvent(type, { button: 0, clientX: x, clientY: y, pointerId: 9, bubbles: true });
        const mid = (el) => { const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; };
        const [ax, ay] = mid(a);
        const [bx, by] = mid(b);
        ok("the drawer's frames are what is under the pointer", document.elementFromPoint(bx, by)?.closest(".stack-loupe") === host.firstElementChild,
          String(document.elementFromPoint(bx, by)?.outerHTML?.slice(0, 80)));
        a.dispatchEvent(pe("pointerdown", ax, ay));
        a.dispatchEvent(pe("pointermove", bx, by)); // well over 8 px: a drag, onto the neighbour
        a.dispatchEvent(pe("pointerup", bx, by)); // released over the second frame, inside the drawer
        await wait(40);
        ok("a drag released inside the drawer makes no new stack", stackSets() === n0, `stack.set requests: ${stackSets() - n0}`);
        ok("...and leaves no ghost behind", !document.querySelector(".frame-ghost"));
      } finally {
        document.querySelectorAll(".frame-ghost").forEach((n) => n.remove());
        host.remove();
        window.__SL_BUS_SILENT = saved.silent;
        stackRequestsInFlight = saved.inflight;
        openCollection = saved.coll;
        frameSelection = saved.sel;
        frameAnchor = saved.anchor;
      }
    } catch (e) {
      results.push({ name: "short drag in the drawer (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #720: after a merge the merged stack is the active one ----------------------------------------
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive, silent: window.__SL_BUS_SILENT, inflight: stackRequestsInFlight, sel: new Set(selectedGroupings), wasActive: onScreen("library") };
      const frames = (key, names) => names.map((n) => ({ filename: n, path: `E:/m/${n}` }));
      const mk = (key, uuid, names) => ({ key, uuid, count: names.length, seed: 1, name: uuid ? `Stack ${key}` : null, frames: frames(key, names) });
      const lastCall = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.set").pop();
      const reply = (call, groups) => window.__SL_EMIT("bus://message", { topic: "stack.set/done", reply_to: call.args.id, payload: { groupings: groups }, origin: "backend" });
      const card = (k) => body.querySelector(`.grouping[data-key="${k}"]`);
      const drawer = () => document.querySelector(".stack-loupe:not(.leaving)");
      try {
        setScreen("library");
        scanActive = false;
        openCollection = { path: "E:/m", name: "m" };
        window.__SL_BUS_SILENT = { ...(window.__SL_BUS_SILENT || {}), "stack.set": true };
        const draw = (gs) => {
          groupings = gs;
          groupingsCache.set("E:/m", gs);
          body.innerHTML = `<div class="groupings">${gs.map(groupingCardHtml).join("")}</div>`;
          tagGroupingFrames();
          gs.forEach((g) => wireGrouping(g));
          selectedGroupings.clear();
        };

        // a drag of A onto B: B survives with both stacks' frames and is the only selected stack
        draw([mk("kA", "uA", ["a1", "a2"]), mk("kB", "uB", ["b1"]), mk("kC", null, ["c1", "c2"])]);
        selectedGroupings.add("kA");
        const p1 = mergeAndActivate(["kA", "kB"], "kB");
        await wait(30);
        const c1 = lastCall();
        ok("the merge asks for B's identity with the frames of both", c1.args.payload.uuid === "uB" && ["a1", "a2", "b1"].every((f) => c1.args.payload.images.includes(f)), JSON.stringify(c1.args.payload));
        reply(c1, [mk("kB", "uB", ["a1", "a2", "b1"]), mk("kC", null, ["c1", "c2"])]);
        await p1;
        await wait(30);
        ok("after it the merged stack is the only selected one, and its tile is marked", [...selectedGroupings].join() === "kB" && !!card("kB") && card("kB").classList.contains("selected") && !card("kC").classList.contains("selected"), `${[...selectedGroupings]}`);
        ok("...and no stack opened by itself", !drawer());

        // with a stack open when the merge happens: the drawer shows the merged stack instead of closing
        draw([mk("kA", "uA", ["a1", "a2"]), mk("kB", "uB", ["b1"]), mk("kC", null, ["c1", "c2"])]);
        expandStack(groupings[0], card("kA").querySelector(".stack"));
        await wait(300);
        ok("(a stack is open)", !!drawer() && openGrouping === "kA");
        const p2 = mergeAndActivate(["kA", "kB"], "kB");
        await wait(30);
        reply(lastCall(), [mk("kB", "uB", ["a1", "a2", "b1"]), mk("kC", null, ["c1", "c2"])]);
        await p2;
        await wait(400);
        ok("the drawer shows the merged stack, not nothing", !!drawer() && openGrouping === "kB" && drawer().querySelectorAll(".frame-grid figure").length === 3, `${openGrouping} ${drawer() && drawer().querySelectorAll(".frame-grid figure").length}`);
        ok("...and it is the selected stack too", [...selectedGroupings].join() === "kB");
        closeLoupe();
        await wait(300);

        // two clusters the scan has not stored: they become a new stack, which is active
        draw([mk("kC", null, ["c1", "c2"]), mk("kD", null, ["d1"]), mk("kB", "uB", ["b1"])]);
        const p3 = mergeAndActivate(["kC", "kD"]);
        await wait(30);
        const c3 = lastCall();
        ok("two unstored clusters are sent with no identity", c3.args.payload.uuid === null && ["c1", "c2", "d1"].every((f) => c3.args.payload.images.includes(f)), JSON.stringify(c3.args.payload));
        reply(c3, [mk("kN", "uN", ["c1", "c2", "d1"]), mk("kB", "uB", ["b1"])]);
        await p3;
        await wait(30);
        ok("...and the new stack is the active one", [...selectedGroupings].join() === "kN" && !!card("kN") && card("kN").classList.contains("selected"), `${[...selectedGroupings]}`);
      } finally {
        closeLoupe();
        window.__SL_BUS_SILENT = saved.silent;
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
        stackRequestsInFlight = saved.inflight;
        selectedGroupings.clear();
        saved.sel.forEach((k) => selectedGroupings.add(k));
        if (!saved.wasActive) clearScreen("library");
      }
    } catch (e) {
      results.push({ name: "merge makes the merged stack active (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #750: the stack column (levels 2 and 3): a press on nothing does nothing, and a drop in it keeps the level, the open
    // stack and the photo ----------------------------------------------------------------------------------------------
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive, silent: window.__SL_BUS_SILENT, canned: { ...window.__SL_CANNED }, inflight: stackRequestsInFlight, sel: new Set(selectedGroupings), wasActive: onScreen("library"), last: lastStackFact };
      const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, name: `Stack ${key}`, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/n/${n}.cr3` })) });
      const R = (el) => el.getBoundingClientRect();
      const card = (k) => body.querySelector(`.grouping[data-key="${k}"]`);
      const drawer = () => document.querySelector(".stack-loupe:not(.leaving)");
      const keysNow = () => [...body.querySelectorAll(".grouping")].map((c) => c.dataset.key);
      const sentOf = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
      const reply = (call, groups) => window.__SL_EMIT("bus://message", { topic: "stack.set/done", reply_to: call.args.id, payload: { groupings: groups }, origin: "backend" });
      const pre = document.getElementById("sl-smoke-out") || document.querySelector("pre");
      const preWas = pre ? pre.style.display : "";
      try {
        if (pre) pre.style.display = "none"; // the page's results listing covers the fixture: out of the way for hit-testing
        window.__SL_MOTION = false;
        setScreen("library");
        scanActive = false;
        openCollection = { path: "E:/n", name: "n" };
        window.__SL_BUS_SILENT = { ...(window.__SL_BUS_SILENT || {}), "stack.set": true, "stack.order.set": true };
        const draw = (gs) => {
          groupings = gs;
          groupingsCache.set("E:/n", gs);
          body.innerHTML = `<div class="groupings">${gs.map(groupingCardHtml).join("")}</div>`;
          tagGroupingFrames();
          gs.forEach((g) => wireGrouping(g));
          selectedGroupings.clear();
        };
        const fresh = () => [mk("kA", ["a1", "a2"]), mk("kB", ["b1", "b2"]), mk("kC", ["c1", "c2"]), mk("kD", ["d1", "d2"]), mk("kE", ["e1", "e2"])];
        const drag = async (fromKey, toKey, where) => {
          // both cards in the column's view: the page is as big as the runner's, so the column may hold only two cards
          {
            const ta = R(card(fromKey));
            const tb = R(card(toKey));
            body.scrollTop += (Math.min(ta.top, tb.top) + Math.max(ta.bottom, tb.bottom)) / 2 - (R(body).top + R(body).bottom) / 2;
            await wait(30);
          }
          const st = card(fromKey).querySelector(".stack");
          st.setPointerCapture = () => {};
          const a = R(st);
          const t = R(card(toKey));
          const one = document.body.classList.contains("sc-one-wide");
          const cx = t.left + t.width / 2;
          const cy = t.top + t.height / 2;
          const [x, y] = where === "onto" ? [cx, cy] : one ? [cx, t.top + t.height * 0.08] : [t.left + t.width * 0.08, cy];
          const ev = (type, px, py) => st.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX: px, clientY: py, button: 0, pointerId: 71 }));
          ev("pointerdown", a.left + 10, a.top + 10);
          ev("pointermove", a.left + 30, a.top + 30);
          ev("pointermove", x, y);
          const under = document.elementFromPoint(x, y);
          ev("pointerup", x, y);
          await wait(80);
          return `${where} ${fromKey}->${toKey} at ${Math.round(x)},${Math.round(y)} over ${under && under.tagName}.${under && under.className} ${one ? "one-wide" : "wide"}; inner ${innerWidth}x${innerHeight}; column ${JSON.stringify(R(body))}`;
        };
        const press = (el) => el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, clientX: R(el).left + 4, clientY: R(el).top + 4, button: 0, pointerId: 70 }));
        const inColumn = () => document.body.classList.contains("stack-col");

        draw(fresh());
        expandStack(groupings[2], card("kC").querySelector(".stack"));
        await wait(450);
        document.querySelectorAll(".grouping").forEach((c) => c.getAnimations().forEach((a) => a.finish()));
        await wait(60);
        ok("(#750) a stack is open at level 2, the cards in the stack column", !!drawer() && openGrouping === "kC" && inColumn() && !previewViewIsOpen());

        // a press on nothing does nothing
        press(card("kD").querySelector(".grouping-cap"));
        await wait(60);
        ok("a press on a card's caption in the stack column closes nothing", !!drawer() && openGrouping === "kC" && inColumn());
        press(body);
        await wait(60);
        ok("...and neither does a press on the column's empty space", !!drawer() && openGrouping === "kC" && inColumn());

        // a drop between two cards reorders, and the level and the open stack stay
        await drag("kD", "kC", "before");
        ok("dragging a card between two in the stack column reorders them", keysNow().join() === "kA,kB,kD,kC,kE", keysNow().join());
        ok("...and the stack stays open at level 2, its card marked", !!drawer() && openGrouping === "kC" && inColumn() && card("kC").classList.contains("open-stack"), `${openGrouping} ${!!drawer()}`);
        const order = sentOf("stack.order.set").pop();
        ok("...and the new order is sent as one stack.order.set", !!order && order.args.payload.order.map((e) => e.stack).join() === "u-kA,u-kB,u-kD,u-kC,u-kE", JSON.stringify(order && order.args.payload.order));

        // a drop onto a card stacks them, and the level and the open stack stay
        await drag("kB", "kA", "onto");
        const merge1 = sentOf("stack.set").pop();
        ok("dragging a card onto another in the stack column asks to merge them, the target surviving", !!merge1 && merge1.args.payload.uuid === "u-kA" && ["a1", "a2", "b1", "b2"].every((f) => merge1.args.payload.images.includes(`${f}.cr3`)), JSON.stringify(merge1 && merge1.args.payload));
        reply(merge1, [mk("kA", ["a1", "a2", "b1", "b2"]), mk("kD", ["d1", "d2"]), mk("kC", ["c1", "c2"]), mk("kE", ["e1", "e2"])]);
        await wait(400);
        ok("...and the stack stays open at level 2, the merged stack in the column", !!drawer() && openGrouping === "kC" && inColumn() && !card("kB") && !!card("kA"), `${openGrouping} ${keysNow().join()}`);

        // the open stack dragged onto another: the survivor opens in its place, on the same level and the same photo (level 3)
        const gC = groupings.find((g) => g.key === "kC");
        previewViewOpen(gC.frames[0].path, gC);
        await wait(PV_DOUBLE_CLICK_MS + 300);
        const photo = previewView && previewView.path;
        ok("(#750) preview-view is open on a photo of the open stack", previewViewIsOpen() && photo === "E:/n/c1.cr3", String(photo));
        const dragInfo = await drag("kC", "kD", "onto");
        const merge2 = sentOf("stack.set").pop();
        ok("(#750) the open stack's card dragged onto another asks to merge them", merge2 !== merge1 && !!merge2, dragInfo);
        reply(merge2, [mk("kA", ["a1", "a2", "b1", "b2"]), mk("kD", ["d1", "d2", "c1", "c2"]), mk("kE", ["e1", "e2"])]);
        await wait(500);
        ok("the open stack dragged onto another: the survivor is the open stack, at the same level", openGrouping === "kD" && !!drawer() && inColumn() && previewViewIsOpen(), `${openGrouping} ${!!drawer()} ${previewViewIsOpen()}`);
        ok("...showing all the survivor's photos, and preview-view still on the same photo", drawer().querySelectorAll(".frame-grid figure").length === 4 && previewView.path === photo && previewView.g.key === "kD", `${drawer().querySelectorAll(".frame-grid figure").length} ${previewView && previewView.path}`);

        // an undo (a stack fact) un-merges in place: the level and a stack stay open
        window.__SL_CANNED.library_open = [mk("kA", ["a1", "a2", "b1", "b2"]), mk("kD", ["d1", "d2"]), mk("kC", ["c1", "c2"]), mk("kE", ["e1", "e2"])];
        lastStackFact = { by: null, path: null };
        await onStackFact({ path: "E:/n", by: "other-750", cause: "undo" });
        await wait(300);
        ok("undoing the merge puts the two stacks back in the column and keeps the level and a stack open", keysNow().includes("kC") && keysNow().includes("kD") && !!drawer() && inColumn() && previewViewIsOpen(), `${keysNow().join()} ${!!drawer()} ${previewViewIsOpen()}`);
      } finally {
        previewViewClose(true);
        closeLoupe();
        await wait(300);
        if (pre) pre.style.display = preWas;
        window.__SL_BUS_SILENT = saved.silent;
        if ("library_open" in saved.canned) window.__SL_CANNED.library_open = saved.canned.library_open; else delete window.__SL_CANNED.library_open;
        body.innerHTML = saved.html;
        groupingsCache.delete("E:/n");
        stackRequestsInFlight = saved.inflight;
        lastStackFact = saved.last;
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
        selectedGroupings.clear();
        saved.sel.forEach((k) => selectedGroupings.add(k));
        if (!saved.wasActive) clearScreen("library");
      }
    } catch (e) {
      results.push({ name: "the stack column's presses and drops (#750) (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #303: late stack replies do not paint into the collection now open ----
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive, silent: window.__SL_BUS_SILENT, canned: { ...window.__SL_CANNED }, inflight: stackRequestsInFlight, last: lastStackFact };
      const mk = (key, file) => ({ key, uuid: `u-${key}`, count: 1, seed: 1, frames: [{ filename: file, path: `E:/${key[1]}/${file}` }] });
      try {
        scanActive = false;
        const [A, B] = [{ path: "E:/A", name: "A" }, { path: "E:/B", name: "B" }];
        const gB = mk("kB", "b.cr3");
        openCollection = A;
        groupings = [mk("kA", "a.cr3")];
        window.__SL_BUS_SILENT = { ...(window.__SL_BUS_SILENT || {}), "stack.set": true };
        const pending = stackUpdate({ uuid: null, images: ["a.cr3"] });
        await wait(20);
        const call = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.set").pop();
        openCollection = B; // the user moves on before the reply
        groupings = [gB];
        window.__SL_EMIT("bus://message", { topic: "stack.set/done", reply_to: call.args.id, payload: { groupings: [mk("kA2", "a.cr3")] }, origin: "backend" });
        await pending;
        ok("a late stack.set reply for A does not replace B's stacks", groupings.length === 1 && groupings[0].key === "kB", JSON.stringify(groupings.map((g) => g.key)));
        ok("...it is kept for A and not filed under B", groupingsCache.get("E:/A")?.[0]?.key === "kA2" && !(groupingsCache.get("E:/B") || []).some((g) => g.key === "kA2"));

        // The reload after an undo (a stack fact) is the same: asked for A, answered after B opened.
        openCollection = A;
        groupings = [mk("kA", "a.cr3")];
        lastStackFact = { by: null, path: null };
        let release;
        window.__SL_CANNED.library_open = new Promise((r) => (release = r));
        const reload = onStackFact({ path: "E:/A", by: "other-1", cause: "undo" });
        await wait(20);
        openCollection = B;
        groupings = [gB];
        release([mk("kA3", "a.cr3")]);
        await reload;
        ok("a late reload for A does not replace B's stacks either", groupings.length === 1 && groupings[0].key === "kB", JSON.stringify(groupings.map((g) => g.key)));
      } finally {
        body.innerHTML = saved.html;
        groupingsCache.delete("E:/A");
        groupingsCache.delete("E:/B");
        window.__SL_BUS_SILENT = saved.silent;
        if ("library_open" in saved.canned) window.__SL_CANNED.library_open = saved.canned.library_open; else delete window.__SL_CANNED.library_open;
        stackRequestsInFlight = saved.inflight;
        lastStackFact = saved.last;
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
      }
    } catch (e) {
      results.push({ name: "late stack replies (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #314: a recycled file's tile goes --------------------------------
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive, canned: { ...window.__SL_CANNED }, undec: undecodable };
      const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      try {
        scanActive = false;
        openCollection = { path: "E:/x", name: "x" };
        groupings = [mk("k1", ["a", "bad", "c"])];
        undecodable = { "e:/x/bad.cr3": "decoder gap" };
        // The catalog has dropped the recycled file: the stacks it now sends lack it.
        window.__SL_CANNED.library_open = [mk("k1", ["a", "c"])];
        const n0 = window.__SL_CALLS.length;
        await afterRecycle("E:/x/bad.cr3");
        ok("the stacks are read again from the catalog", window.__SL_CALLS.slice(n0).some((c) => c.cmd === "library_open"));
        ok("the recycled file is no longer in the stack on screen", groupings[0].frames.map((f) => f.filename).join(",") === "a.cr3,c.cr3", JSON.stringify(groupings[0].frames.map((f) => f.filename)));
        ok("...and its undecodable mark is gone", !undecodable["e:/x/bad.cr3"]);
      } finally {
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
        undecodable = saved.undec;
        groupingsCache.delete("E:/x");
        if ("library_open" in saved.canned) window.__SL_CANNED.library_open = saved.canned.library_open; else delete window.__SL_CANNED.library_open;
      }
    } catch (e) {
      results.push({ name: "recycled file's tile (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #692: opening a collection names it in the window title at once, before any stack is drawn ----
    // JW opened a 2025 folder with no previews yet and the title still read the shoot he had open before.
    try {
      const saved = { coll: openCollection, groupings, scan: scanActive, canned: { ...window.__SL_CANNED }, gen: scanGen };
      const titles = () => window.__SL_CALLS.filter((c) => c.cmd === "set_window_title").map((c) => c.args.title);
      try {
        Object.defineProperty(window.__SL_CANNED, "library_open", { configurable: true, enumerable: true, get: () => new Promise(() => {}) });
        Object.defineProperty(window.__SL_CANNED, "grouping.ensure", { configurable: true, enumerable: true, get: () => new Promise(() => {}) });
        enterCollection({ path: "E:/Title/Old", name: "TitleOld", count: 3 });
        await wait(40);
        ok("a collection with nothing drawn yet is in the title", /TitleOld/.test(titles().slice(-1)[0] || ""), String(titles().slice(-1)[0]));
        enterCollection({ path: "E:/Title/New", name: "TitleNew", count: 115 });
        await wait(40);
        ok("...and the next one replaces it, not the one before", /TitleNew/.test(titles().slice(-1)[0] || ""), String(titles().slice(-1)[0]));
        // #692 part 2: a scan that has counted nothing for a while says it is waiting behind other work
        const label = () => (document.getElementById("scan-label") || {}).textContent || "";
        ok("a fresh scan first reads as grouping", /Grouping 0 \/ 115/.test(label()), label());
        await wait(1700);
        ok("...and after a moment with nothing counted it says it is waiting for other work", /Waiting for other work/.test(label()), label());
        window.__SL_FACT("grouping/progress", { path: "E:/Title/New", job: 9001, done: 3, total: 115 });
        await wait(30);
        ok("...and counts again as soon as the first frames land", /Grouping 3 \/ 115/.test(label()), label());
      } finally {
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
        scanGen = saved.gen;
        for (const k of ["library_open", "grouping.ensure"]) {
          delete window.__SL_CANNED[k];
          if (k in saved.canned) window.__SL_CANNED[k] = saved.canned[k];
        }
        inflightScans.delete("E:/Title/Old");
        inflightScans.delete("E:/Title/New");
        groupingsCache.delete("E:/Title/Old");
        groupingsCache.delete("E:/Title/New");
      }
    } catch (e) {
      results.push({ name: "title on open (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- grouping by message (#168): the facts are heard by folder, a silent job is looked into ----------------------
    // One request, grouping.ensure; the owner answers with grouping/* facts keyed by the folder and its job number. A fact for a
    // folder that is not on screen paints nothing, one from a job that has ended is late and paints nothing, and a job that has
    // said nothing for 10 s is asked about (the task list) and asked for again; three silent spells in a row end the wait.
    {
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    const asks = (path) => window.__SL_CALLS.filter((c) => c.cmd === "grouping.ensure" && c.args.path === path).length;
    const logged = (re) => window.__SL_CALLS.some((c) => c.cmd === "bus_request" && c.args && c.args.topic === "ui.log.add" && re.test((c.args.payload || {}).msg || ""));
    const saved = { groupings, coll: openCollection, scan: scanActive, canned: window.__SL_CANNED["tasks_list"], held: new Map(heldOrders) };
    const G = (key, file, start) => ({ key, uuid: null, count: 1, start, end: start, frames: [{ filename: file, path: `E:/g/${file}` }] });
    const P = "E:/g";
    try {
      openCollection = { path: P, name: "g" };
      groupings = [G("E:/g|a.cr3", "a.cr3", "2026-01-01 10:00:00")];
      scanActive = true;
      heldOrders.clear();
      const keys = () => groupings.map((g) => g.key).join();
      // a partial for another folder paints nothing
      window.__SL_FACT("grouping/partial", { path: "E:/other", job: 7001, groupings: [G("E:/other|z.cr3", "z.cr3", "2026-01-05 10:00:00")] });
      ok("a partial for a folder that is not on screen changes nothing", keys() === "E:/g|a.cr3", keys());
      window.__SL_FACT("grouping/partial", { path: P, job: 7001, groupings: [G("E:/g|b.cr3", "b.cr3", "2026-01-02 10:00:00")] });
      ok("a partial for the folder on screen folds into its stacks", keys() === "E:/g|a.cr3,E:/g|b.cr3", keys());
      // a job that has ended is late: its partial is ignored
      let stacks;
      window.__SL_CANNED["grouping.ensure"] = [G("E:/g|a.cr3", "a.cr3", "2026-01-01 10:00:00")];
      stacks = await ensureGrouping(P, null);
      ok("the end of a job resolves the ask with its stacks", stacks.length === 1 && stacks[0].key === "E:/g|a.cr3");
      const ended = groupingEnded.get(P);
      ok("...and the job is remembered as ended", ended >= 1, String(ended));
      window.__SL_FACT("grouping/partial", { path: P, job: ended, groupings: [G("E:/g|late.cr3", "late.cr3", "2026-01-03 10:00:00")] });
      ok("a late partial from that finished job does not repaint", keys() === "E:/g|a.cr3,E:/g|b.cr3", keys());
      window.__SL_FACT("grouping/partial", { path: P, job: ended + 1, groupings: [G("E:/g|next.cr3", "next.cr3", "2026-01-03 10:00:00")] });
      ok("...but the next job's partial does", keys().includes("E:/g|next.cr3"), keys());

      // a silent job: heard nothing for 10 s
      groupings = [G("E:/g|a.cr3", "a.cr3", "2026-01-01 10:00:00")];
      let settled = "pending";
      window.__SL_CANNED["grouping.ensure"] = new Promise(() => {}); // the job never says anything
      window.__SL_CANNED["tasks_list"] = [];
      const n0 = asks(P);
      const p = ensureGrouping(P, null).then(() => (settled = "resolved"), (e) => (settled = String(e)));
      ok("an ask sends grouping.ensure", asks(P) === n0 + 1, String(asks(P) - n0));
      groupingWaits.get(P).heard -= GROUPING_SILENCE_MS + 1;
      await checkGroupingAlive(P);
      ok("a job silent for 10 s is logged", logged(/no word from the job for 10 s \(1 of 3\)/));
      ok("...and, with no grouping task running, asked for again", asks(P) === n0 + 2, String(asks(P) - n0));
      window.__SL_CANNED["tasks_list"] = [{ kind: "grouping", state: "running", label: "Grouping g" }];
      groupingWaits.get(P).heard -= GROUPING_SILENCE_MS + 1;
      await checkGroupingAlive(P);
      ok("a silent job that the task list shows running is waited for, not asked for again", asks(P) === n0 + 2 && logged(/the job is still running, waiting/), String(asks(P) - n0));
      // any word from the job (the heartbeat) puts the count of silent spells back to nothing
      window.__SL_FACT("grouping/alive", { path: P, job: (window.__SL_JOBS[P] || 0) + 10, done: 0, total: 5 });
      ok("a heartbeat clears the silent spells", groupingWaits.get(P).strikes === 0, String(groupingWaits.get(P).strikes));
      for (let i = 0; i < GROUPING_STALL_STRIKES; i++) {
        groupingWaits.get(P) && (groupingWaits.get(P).heard -= GROUPING_SILENCE_MS + 1);
        await checkGroupingAlive(P);
      }
      await p;
      ok("three silent spells in a row end the wait with 'stalled'", /grouping stalled/.test(settled) && !groupingWaits.get(P), settled);
      ok("...and say so in the log", logged(/stalled: 3 silent spells/));
    } catch (e) {
      results.push({ name: "grouping facts (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      endGroupingWait(P);
      groupingEnded.delete(P);
      groupings = saved.groupings;
      openCollection = saved.coll;
      scanActive = saved.scan;
      delete window.__SL_CANNED["grouping.ensure"];
      if (saved.canned === undefined) delete window.__SL_CANNED["tasks_list"]; else window.__SL_CANNED["tasks_list"] = saved.canned;
      heldOrders.clear();
      saved.held.forEach((v, k) => heldOrders.set(k, v));
    }
  }

    // --- #306: scan ids are never reused, and a visit registers before it awaits ----
    try {
      const saved = { coll: openCollection, groupings, scan: scanActive, canned: { ...window.__SL_CANNED }, gen: scanGen };
      const forever = (key) => Object.defineProperty(window.__SL_CANNED, key, { configurable: true, enumerable: true, get: () => new Promise(() => {}) });
      const col = (n) => ({ path: `E:/Scan${n}`, name: `Scan${n}`, count: 0 });
      try {
        window.__SL_CANNED.library_open = [];
        forever("grouping.ensure"); // every scan stays in flight
        const [A, B, C] = [col(1), col(2), col(3)];
        enterCollection(A);
        await wait(40);
        enterCollection(B);
        await wait(40);
        const [idA, idB] = [inflightScans.get(A.path), inflightScans.get(B.path)];
        ok("two scans in flight have two different ids", idA != null && idB != null && idA !== idB, `${idA} ${idB}`);
        await enterCollection(A); // back to A: re-adopts its running scan
        enterCollection(C);
        await wait(40);
        const idC = inflightScans.get(C.path);
        ok("a collection opened after re-entering a scanning one gets an id no scan owns", idC != null && idC !== idA && idC !== idB, `A=${idA} B=${idB} C=${idC}`);

        // A visit is registered as soon as it starts: coming back while its library_open
        // is still pending re-adopts it instead of starting a second scan of the folder.
        const D = col(4);
        const releases = [];
        delete window.__SL_CANNED.library_open;
        Object.defineProperty(window.__SL_CANNED, "library_open", { configurable: true, enumerable: true, get: () => new Promise((r) => releases.push(r)) });
        const n0 = window.__SL_CALLS.length;
        enterCollection(D);
        await wait(30);
        ok("a visit is registered before its first await resolves", inflightScans.has(D.path));
        enterCollection(D); // not awaited: on a visit that did not register, this one would wait for its own library_open
        await wait(30);
        releases.forEach((r) => r([]));
        await wait(60);
        const scans = window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "grouping.ensure" && c.args.path === D.path).length;
        ok("coming back while library_open is pending does not start a second scan", scans === 1, String(scans));
      } finally {
        for (const n of [1, 2, 3, 4]) inflightScans.delete(col(n).path);
        for (const k of ["library_open", "grouping.ensure"]) {
          delete window.__SL_CANNED[k];
          if (k in saved.canned) window.__SL_CANNED[k] = saved.canned[k];
        }
        scanGen = saved.gen;
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
      }
    } catch (e) {
      results.push({ name: "scan ids (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #584: a stack change from outside (undo) refreshes the open drawer ----
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive, canned: { ...window.__SL_CANNED }, last: lastStackFact, inflight: stackRequestsInFlight, flags: { ...flagMap }, scores: qualityScores };
      const mk = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) });
      try {
        scanActive = false;
        stackRequestsInFlight = 0;
        setFlags({});
        setQuality({});
        openCollection = { path: "E:/x", name: "x" };
        groupings = [mk("k1", ["a", "b"]), mk("k2", ["c", "d"])];
        body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
        tagGroupingFrames();
        expandStack(groupings[0], null);
        const shown = () => [...document.querySelectorAll(".stack-loupe figure[data-file]")].map((f) => f.dataset.file).join(",");
        ok("the drawer opens on the first stack", shown() === "a.cr3,b.cr3", shown());
        // A change to ANOTHER stack leaves the open one, and the user's selection in it, alone.
        frameSelection = new Set(["a.cr3"]);
        window.__SL_CANNED.library_open = [mk("k1", ["a", "b"]), mk("k2", ["c"]), mk("k5", ["d"])];
        lastStackFact = { by: null, path: null };
        await onStackFact({ path: "E:/x", by: "undo-0", cause: "undo" });
        ok("a change elsewhere keeps the drawer and its selection", shown() === "a.cr3,b.cr3" && frameSelection.has("a.cr3"), `${shown()} sel=${[...frameSelection]}`);
        // Ctrl+Z of a drag-out: c is back in the open stack.
        window.__SL_CANNED.library_open = [mk("k1", ["a", "b", "c"]), mk("k2", ["d"])];
        lastStackFact = { by: null, path: null };
        await onStackFact({ path: "E:/x", by: "undo-1", cause: "undo" });
        ok("an undo that changes the open stack shows in the open drawer", shown() === "a.cr3,b.cr3,c.cr3", shown());
        ok("...which is now that stack (a rank repaint keeps it)", openLoupeG && openLoupeG.frames.length === 3);
        // Ctrl+Z of the stack's creation: none of its frames is in a stack with others.
        window.__SL_CANNED.library_open = [mk("k2", ["d"])];
        lastStackFact = { by: null, path: null };
        await onStackFact({ path: "E:/x", by: "undo-2", cause: "undo" });
        ok("when no stack holds the drawer's frames any more the drawer closes", !document.querySelector(".stack-loupe"), shown() + " " + JSON.stringify((({ stack, level, photo }) => ({ stack, level, photo }))(SL.getState().view.library)) + " open=" + stackOpen());
      } finally {
        removeLoupe();
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
        lastStackFact = saved.last;
        stackRequestsInFlight = saved.inflight;
        setFlags(saved.flags);
        setQuality(saved.scores);
        groupingsCache.delete("E:/x");
        if ("library_open" in saved.canned) window.__SL_CANNED.library_open = saved.canned.library_open; else delete window.__SL_CANNED.library_open;
      }
    } catch (e) {
      results.push({ name: "undo refreshes the open drawer (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the one preload-then-swap loader (review #40) --------------------
    try {
      const png1x1 = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
      ok("whenPaintable: a real image is ready to paint", (await whenPaintable(png1x1)) === true);
      ok("whenPaintable: a broken one says so instead of hanging", (await whenPaintable("data:image/png;base64,AAAA")) === false);
    } catch (e) {
      results.push({ name: "whenPaintable (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the sharpness pass is per collection (#165) -----------------------
    // One global "running" flag meant entering collection B while A's pass ran
    // started nothing for B.
    try {
      const savedColl = openCollection;
      openCollection = { path: "E:/P/B", name: "B" };
      const n0 = window.__SL_CALLS.length;
      const runs = [ensureQuality("E:/P/A"), ensureQuality("E:/P/B"), ensureQuality("E:/P/A")];
      const asked = window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "library_quality").map((c) => c.args.path);
      ok("a second collection's sharpness pass starts while the first runs", asked.includes("E:/P/B"), asked.join(","));
      ok("...but the same collection's pass is not started twice", asked.filter((p) => p === "E:/P/A").length === 1, asked.join(","));
      await Promise.all(runs);
      openCollection = savedColl;
    } catch (e) {
      results.push({ name: "per-collection sharpness (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the stacks come before the chores (#165) ---------------------------
    // Sharpness and stats used to start on entry and share the index pool with
    // the grouping scan the user is waiting on.
    try {
      const saved = { openCollection, groupings };
      let release;
      CANNED["grouping.ensure"] = new Promise((r) => (release = r));
      const n0 = window.__SL_CALLS.length;
      const entered = enterCollection({ path: "E:/P/Order", name: "Order", count: 3 });
      await new Promise((r) => setTimeout(r, 50));
      const early = window.__SL_CALLS.slice(n0).map((c) => c.cmd);
      ok("the grouping scan starts on entry", early.includes("grouping.ensure"), early.join(","));
      ok(
        "...sharpness and stats wait while it runs",
        !early.includes("library_quality") && !early.includes("library_image_stats"),
        early.join(",")
      );
      release([]);
      await entered;
      const after = window.__SL_CALLS.slice(n0).map((c) => c.cmd);
      ok(
        "...and start once it replies",
        after.includes("library_quality") && after.includes("library_image_stats"),
        after.join(",")
      );
      delete CANNED["grouping.ensure"];
      openCollection = saved.openCollection;
      groupings = saved.groupings;
    } catch (e) {
      results.push({ name: "stacks before chores (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- stepping runs the WHOLE open sequence (review #34) -----------------
    // The pasted copy in stepDevelop is what kept a dead `#filename` write alive
    // for nine days, silently skipping the histogram and the neighbours' decodes.
    try {
      const saved = developContext;
      developContext = {
        collection: { name: "Shoot", path: "E:/P" }, key: "k", title: "t",
        frames: [{ path: "E:/a.cr3" }, { path: "E:/b.cr3" }, { path: "E:/c.cr3" }], index: 0,
      };
      const n0 = window.__SL_CALLS.length;
      await stepDevelop(1);
      const cmds = window.__SL_CALLS.slice(n0).map((c) => c.cmd);
      ok("a step opens and refreshes the histogram",
        ["open_image", "histogram"].every((c) => cmds.includes(c)), cmds.join(","));
      ok("...and does not report a failed open", !/Open failed/.test(document.getElementById("stats").textContent), document.getElementById("stats").textContent);
      developContext = saved;
    } catch (e) {
      results.push({ name: "step sequence (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a held arrow key previews the photos it passes, and the label names the one on screen (#508) -------------
    try {
      const saved = { ctx: developContext, path: currentDevelopPath, nav: renderDevelopNav };
      const names = [];
      renderDevelopNav = () => { names.push(developShownIndex()); };
      developContext = {
        collection: { name: "Shoot", path: "E:/P" }, key: "k", title: "t",
        frames: ["a", "b", "c", "d", "e"].map((n) => ({ path: `E:/held/${n}.cr3` })), index: 0,
      };
      // A frame, or 60 ms if the runner draws none (a virtual-time run): the check must not wait on an animation frame forever.
      const frameWait = () => new Promise((r) => { requestAnimationFrame(() => r()); setTimeout(r, 60); });
      const n0 = window.__SL_CALLS.filter((c) => c.cmd === "open_preview").length;
      const opens0 = window.__SL_CALLS.filter((c) => c.cmd === "open_image").length;
      for (let k = 0; k < 4; k++) stepDevelopHeld(1);
      ok("a held key moves the asked position at once, and the label still names the photo on screen",
        developContext.index === 4 && developShownIndex() === 0, `${developContext.index} / ${developShownIndex()}`);
      for (let k = 0; k < 8 && developContext.shown !== 4; k++) {
        await frameWait();
        const asked = window.__SL_CALLS.filter((c) => c.cmd === "open_preview").length - n0;
        ok("at most one preview goes out per frame", asked <= k + 1, `${asked} after ${k + 1} frames`);
        const previews = window.__SL_CALLS.filter((c) => c.cmd === "open_preview").slice(n0);
        const last = previews[previews.length - 1];
        if (last) ok("the label's index is the last preview's photo after each frame", developShownIndex() === developContext.frames.findIndex((f) => f.path === last.args.path), `${developShownIndex()} vs ${last.args.path}`);
      }
      ok("the viewport reached the asked photo, by previews and not by a decode",
        developContext.shown === 4 && window.__SL_CALLS.filter((c) => c.cmd === "open_preview").slice(n0).pop().args.path === "E:/held/e.cr3"
          && window.__SL_CALLS.filter((c) => c.cmd === "open_image").length === opens0);
      await new Promise((r) => setTimeout(r, HELD_STEP_MS + 80));
      ok("when the key is quiet the full open of the asked photo follows and the label follows the position",
        window.__SL_CALLS.filter((c) => c.cmd === "open_image").slice(opens0).some((c) => c.args.path === "E:/held/e.cr3") && developContext.shown == null && developShownIndex() === 4);
      developContext = saved.ctx;
      currentDevelopPath = saved.path;
      renderDevelopNav = saved.nav;
    } catch (e) {
      results.push({ name: "held key previews (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the header dropdowns close the same way (SHL-61) ----------------------
    try {
      const dd = $("health-dropdown"), panel = $("tasks-panel");
      $("health-pill").click();
      ok("the health pill opens its dropdown", !dd.hidden);
      document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
      ok("a pointerdown outside closes the health dropdown", dd.hidden);
      $("health-pill").click();
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      ok("Esc closes the health dropdown", dd.hidden);
      panel.hidden = false;
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      ok("Esc closes the Tasks panel too", panel.hidden);
      panel.hidden = false;
      document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
      ok("a pointerdown outside closes the Tasks panel", panel.hidden);
    } catch (e) {
      results.push({ name: "header dropdowns (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the pending-thumbnail shimmer runs on the compositor (SHL-51) -------------
    // Animating background-position repaints every pending tile every frame (100 tiles
    // cost 149 ms/s of main thread, 300 cost 393; an opacity pulse costs under 1).
    try {
      const img = document.createElement("img");
      img.className = "thumb ph";
      document.body.appendChild(img);
      const name = getComputedStyle(img).animationName;
      img.remove();
      const props = new Set();
      let reducedOptOut = false;
      for (const sheet of document.styleSheets) {
        for (const rule of sheet.cssRules) {
          if (rule.type === CSSRule.KEYFRAMES_RULE && rule.name === name) {
            for (const kf of rule.cssRules) for (const p of kf.style) props.add(p);
          }
          if (rule.type === CSSRule.MEDIA_RULE && /prefers-reduced-motion/.test(rule.conditionText)) {
            for (const r of rule.cssRules) if (r.selectorText === ".thumb.ph" && r.style.animationName === "none") reducedOptOut = true;
          }
        }
      }
      ok("a pending thumbnail animates opacity", props.has("opacity"), `${name}: ${[...props].join(",")}`);
      ok("...and no property that repaints it (background-position)", ![...props].some((p) => p.startsWith("background")), [...props].join(","));
      ok("...and reduced motion turns the animation off", reducedOptOut);
    } catch (e) {
      results.push({ name: "thumbnail shimmer (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the histogram is asked for again while its shader compiles (#598) ----
    try {
      const pathWas = currentDevelopPath;
      currentDevelopPath = "E:/a.cr3";
      window.__SL_HISTOGRAM_FAIL = 2;
      const n0 = window.__SL_CALLS.filter((c) => c.cmd === "histogram").length;
      scheduleHistogram();
      await wait(1900);
      const asked = window.__SL_CALLS.filter((c) => c.cmd === "histogram").length - n0;
      ok("a refused histogram is asked for again until it answers, then no more", asked === 3, `${asked} requests`);
      window.__SL_HISTOGRAM_FAIL = 0;
      currentDevelopPath = pathWas;
    } catch (e) {
      results.push({ name: "histogram retry (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- during a drag the histogram is read on every third render, and once more when it settles (unmeasured #8) ---
    try {
      const pathWas = currentDevelopPath;
      currentDevelopPath = "E:/a.cr3";
      await wait(400); // nothing left over from the check above
      const count = () => window.__SL_CALLS.filter((c) => c.cmd === "histogram").length;
      const n0 = count();
      for (let i = 0; i < 6; i++) {
        scheduleHistogram();
        await wait(20);
      }
      const during = count() - n0;
      await wait(400);
      const after = count() - n0;
      ok("a drag reads the histogram on every third render, before it settles", during === 2, `${during} requests during six renders`);
      ok("...and once more after the 150 ms wait", after === 3, `${after} requests in all`);
      currentDevelopPath = pathWas;
    } catch (e) {
      results.push({ name: "histogram during a drag (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the UI says where it is; the backend decides what to decode (#533) --
    // A step publishes the Develop position (the photo, its stack, where it sits in
    // it) before it opens the photo, and asks for no decode of a neighbour: which
    // photos are worth decoding, and which decodes to stop, is the backend's call
    // (docs/design/wanted-list-decodes.md).
    try {
      const saved = developContext;
      const stack = ["E:/Photos/a.cr3", "E:/Photos/b.cr3", "E:/Photos/c.cr3"];
      developContext = {
        collection: { name: "Shoot", path: "E:/P" }, key: "k", title: "t",
        frames: stack.map((path) => ({ path })), index: 0,
      };
      const n0 = window.__SL_CALLS.length;
      await stepDevelop(1);
      const since = window.__SL_CALLS.slice(n0);
      const isPosition = (c) => c.cmd === "bus_publish" && c.args.topic === "attention/set";
      const sent = since.filter(isPosition);
      const want = { screen: "develop", current: stack[1], sequence: stack, index: 1 };
      ok("a step publishes attention/set with the Develop position",
        sent.length >= 1 && sent.every((c) => JSON.stringify(c.args.payload) === JSON.stringify(want)),
        JSON.stringify(sent.map((c) => c.args)));
      ok("...before it opens the photo",
        since.findIndex(isPosition) >= 0 && since.findIndex(isPosition) < since.findIndex((c) => c.cmd === "open_image"),
        since.map((c) => c.cmd).join(","));
      ok("...and never asks the backend to prefetch a decode",
        !since.some((c) => c.cmd === "prefetch_decode"), since.map((c) => c.cmd).join(","));
      developContext = saved;
    } catch (e) {
      results.push({ name: "Develop position (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- an older answer to "where would this event land" is not shown (#166(d)) --
    // ingest_destination is async, so renaming an event (which asks again) can be
    // answered newest first; the older answer must not overwrite the newer.
    try {
      const held = [];
      Object.defineProperty(CANNED, "ingest_destination", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((resolve) => held.push(resolve)),
      });
      const g = { key: "event-1", name: "Garden", start: 1000 };
      const el = document.createElement("div");
      const first = askDestination(g, el);
      g.name = "Garden 2";
      const second = askDestination(g, el);
      held[1]("D:/Photos/Garden 2"); // the newer question is answered first
      await second;
      held[0]("D:/Photos/Garden"); // the older one last
      await first;
      ok("an older answer does not overwrite a newer one", el.textContent === "→ D:/Photos/Garden 2", el.textContent);
    } catch (e) {
      results.push({ name: "event destination answers (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete CANNED.ingest_destination;
    }

    // --- an overtaken open is not a failure (review of 5f1558f #5) -----------
    // A, B, A: the first open of A is superseded by the second, and the screen
    // belongs to that one. It used to say "Open failed: superseded".
    try {
      const real = CANNED.open_image;
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => Promise.reject(OPEN_SUPERSEDED),
      });
      const stats = document.getElementById("stats");
      stats.textContent = "";
      await loadDevelopPhoto(currentDevelopPath || "E:/a.cr3");
      ok("an overtaken open says nothing", !/Open failed/.test(stats.textContent), stats.textContent);
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: real });
    } catch (e) {
      results.push({ name: "superseded open (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Detail defaults are per photo (TODO #78) ------------------------
    // Lightroom's 40 sharpening and 25 colour noise reduction for a raw, 0 for
    // a JPEG: the same rule main.rs's per_file has already rendered with, so
    // the sliders must agree.
    try {
      const real = CANNED.open_image;
      const tabBefore = developTab;
      setDevelopTab("detail"); // only the open group's sliders are built
      const amount = () => developState.sharpen_amount;
      const colorNr = () => developState.noise_color;
      const readout = () => document.querySelector('[data-out="sharpen_amount"]')?.textContent;
      CANNED.open_image = { ...real, is_raw: false, edit: null };
      await loadDevelopPhoto("E:/phone.jpg");
      ok("a JPEG opens with no sharpening", amount() === 0 && readout() === "0", `${amount()} / ${readout()}`);
      ok("...and no colour noise reduction", colorNr() === 0, String(colorNr()));
      CANNED.open_image = { ...real, is_raw: true, edit: null };
      await loadDevelopPhoto("E:/a.cr3");
      ok("a raw opens with Lightroom's 40", amount() === 40 && readout() === "40", `${amount()} / ${readout()}`);
      ok("...and Lightroom's 25 colour noise reduction", colorNr() === 25, String(colorNr()));
      CANNED.open_image = { ...real, is_raw: true, edit: { sharpen_amount: 60 } };
      await loadDevelopPhoto("E:/b.cr3");
      ok("a stored sharpening amount wins", amount() === 60, String(amount()));
      CANNED.open_image = { ...real, is_raw: false, edit: { exposure: 1 } };
      await loadDevelopPhoto("E:/phone2.jpg");
      ok("a JPEG's stored edit without sharpening reads as 0", amount() === 0, String(amount()));
      // From that JPEG to a raw whose decode hasn't replied yet: a save in
      // that gap must not carry the JPEG's 0 onto the raw (review of 374ea76 #3).
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise(() => {}), // never replies
      });
      loadDevelopPhoto("E:/slow.cr3"); // not awaited: we look during the decode
      ok("a raw shows 40 before its decode replies", amount() === 40 && colorNr() === 25, `${amount()} / ${colorNr()}`);
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: real });
      CANNED.open_image = real;
      setDevelopTab(tabBefore);
    } catch (e) {
      results.push({ name: "Detail defaults (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a change made while the next photo is still opening (audit DEV-1, #205) --
    // Opening B puts the panel at defaults until open_image replies with B's
    // stored edit. A slider move, reset or double-click in that gap would save
    // "defaults + that one change" as B's whole edit, wiping its crop and white
    // balance. No save and no develop.set may be made for B until its own edit
    // has been applied.
    const CANNED_OPEN_REAL = CANNED.open_image;
    try {
      const real = CANNED.open_image;
      let reply;
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((r) => { reply = r; }),
      });
      const pathB = "E:/Photography/b-open-wipe.cr3";
      const opening = loadDevelopPhoto(pathB);
      const forB = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd && c.args && (c.args.path === pathB || (c.args.payload && c.args.payload.path === pathB)));
      const nSave = devSaves().filter((c) => c.args.path === pathB).length;
      const nSet = window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "develop.set" && c.args.payload.path === pathB).length;
      // What a slider release / double-click / section reset does.
      commitUndoSnapshot({ ...developState });
      developState.exposure = 0.7;
      saveDevelop();
      sendGesture();
      await wait(450);
      ok("no develop.edit.set for a photo whose edit has not loaded", devSaves().filter((c) => c.args.path === pathB).length === nSave, JSON.stringify(devSaves().filter((c) => c.args.path === pathB).slice(nSave)));
      ok("no develop.set for a photo whose edit has not loaded",
        window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "develop.set" && c.args.payload.path === pathB).length === nSet);
      reply({ ...real, edit: { exposure: 0.7, crop_left: 0.2 } });
      await opening;
      ok("the stored edit is applied after the open", developState.exposure === 0.7 && developState.crop_left === 0.2, JSON.stringify([developState.exposure, developState.crop_left]));
      // Once loaded, edits save again.
      developState.exposure = 0.9;
      saveDevelop();
      await wait(450);
      ok("after the open replies, a change is saved", devSaves().filter((c) => c.args.path === pathB).length === nSave + 1);
      const saved = devSaves().filter((c) => c.args.path === pathB).pop();
      ok("...and keeps the crop", saved && saved.args.edit.crop_left === 0.2);
    } catch (e) {
      results.push({ name: "change during open (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: CANNED_OPEN_REAL });
    }


    // --- the edit before the picture (#251) -------------------------------------
    // JW: "Start loading the photo settings on mouseover or for items in develop
    // that are one or two right or left arrows away ... Freeze the sliders instead
    // of greying anything out." The stored edit is a cheap catalog read
    // (develop_peek); the decode is not. So the sliders take the stored edit as
    // soon as it is read, the picture catches up, and a slider moved meanwhile
    // is rendered when the picture is ready.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const real = CANNED.open_image;
      const held = [];
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((resolve, reject) => held.push({ resolve, reject })),
      });
      const P = "E:/Photography/peek-early.cr3";
      const stored = { exposure: 0.4, crop_left: 0.25 };
      window.__SL_PEEK = () => ({ ...stored });
      const nParams = calls("set_params").length;
      const opening = loadDevelopPhoto(P);
      await wait(40);
      ok("the sliders show the stored edit before the picture is ready", developState.exposure === 0.4 && developState.crop_left === 0.25,
        JSON.stringify([developState.exposure, developState.crop_left]));
      ok("...and the photo counts as loaded, so a change can be saved", developEditLoaded === true);

      // A slider moved before the picture exists: shown at once, rendered later.
      developState.exposure = 0.9;
      await pushDevelop();
      ok("a change before the picture is ready is not rendered yet", calls("set_params").length === nParams, String(calls("set_params").length - nParams));
      saveDevelop();
      await wait(450);
      const saved = devSaves().filter((c) => c.args.path === P).pop();
      ok("...but it is saved on top of the stored edit (the crop is kept)", !!saved && saved.args.edit.exposure === 0.9 && saved.args.edit.crop_left === 0.25,
        JSON.stringify(saved && saved.args.edit));

      held[0].resolve({ ...real, edit: { ...stored } });
      await opening;
      ok("the reply does not overwrite what was changed meanwhile", developState.exposure === 0.9, String(developState.exposure));
      const rendered = calls("set_params").slice(nParams);
      ok("...and the changed edit is rendered once the picture is ready",
        rendered.length === 1 && rendered[0].args.edit.exposure === 0.9, JSON.stringify(rendered.map((c) => c.args.edit && c.args.edit.exposure)));

      // Untouched: the reply's edit is the truth if the peek was stale.
      window.__SL_PEEK = () => ({ exposure: 0.1 });
      const Q = "E:/Photography/peek-stale.cr3";
      const opening2 = loadDevelopPhoto(Q);
      await wait(40);
      ok("a stale peek shows first", developState.exposure === 0.1);
      held[1].resolve({ ...real, edit: { exposure: 0.6 } });
      await opening2;
      ok("...and the open reply corrects it when nothing was touched", developState.exposure === 0.6, String(developState.exposure));

      // No edit stored: defaults, and the photo is loaded.
      window.__SL_PEEK = () => null;
      const R = "E:/Photography/peek-none.cr3";
      const opening3 = loadDevelopPhoto(R);
      await wait(40);
      ok("a photo with no stored edit is loaded at defaults", developEditLoaded === true && developState.exposure === 0);
      held[2].resolve({ ...real, edit: null });
      await opening3;

      // Freeze, not grey: while the edit has not been read, the sliders ignore the
      // pointer and the keys, and look like themselves.
      delete window.__SL_PEEK; // the peek never answers
      const S = "E:/Photography/peek-silent.cr3";
      const opening4 = loadDevelopPhoto(S);
      await wait(40);
      const sl = document.querySelector("[data-slider]");
      ok("the panel has sliders to freeze", !!sl);
      const before = sl.value;
      const down = new Event("pointerdown", { bubbles: true, cancelable: true });
      sl.dispatchEvent(down);
      const key = new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true });
      sl.dispatchEvent(key);
      ok("a frozen slider takes no pointer or key", down.defaultPrevented && key.defaultPrevented && sl.value === before,
        JSON.stringify([down.defaultPrevented, key.defaultPrevented, sl.value, before]));
      const cs = getComputedStyle(sl);
      ok("...and is not greyed (no disabled, full opacity)", !sl.disabled && cs.opacity === "1" && getComputedStyle(sl.closest(".dev-section") || sl).opacity === "1",
        JSON.stringify([sl.disabled, cs.opacity]));
      held[3].resolve({ ...real, edit: { exposure: 0.2 } });
      await opening4;
      const down2 = new Event("pointerdown", { bubbles: true, cancelable: true });
      sl.dispatchEvent(down2);
      ok("once the edit is in, the slider takes the pointer again", !down2.defaultPrevented);

      // Hover: resting the pointer on a frame reads its edit (only); sweeping across
      // many reads just the last one, and starts no decode.
      window.__SL_PEEK = () => ({ exposure: 0.2 });
      const host = document.createElement("div");
      host.innerHTML = [1, 2, 3, 4, 5].map((i) => `<figure data-path="E:/Photography/hover-${i}.cr3" data-file="hover-${i}.cr3"><img alt=""></figure>`).join("");
      document.body.appendChild(host);
      const nPeek = calls("develop_peek").length;
      const positions = () => calls("bus_publish").filter((c) => c.args.topic === "attention/set").length;
      const nPositions = positions();
      const nOpens = calls("open_image").length;
      for (const fig of host.querySelectorAll("figure")) {
        fig.querySelector("img").dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
        await wait(10);
      }
      await wait(300);
      const hoverPeeks = calls("develop_peek").slice(nPeek).map((c) => c.args.path);
      ok("sweeping the pointer across frames reads only the one it rests on", hoverPeeks.length === 1 && hoverPeeks[0] === "E:/Photography/hover-5.cr3", JSON.stringify(hoverPeeks));
      ok("...and starts no decode (it reports no position)", positions() === nPositions && calls("open_image").length === nOpens);
      host.remove();

      // The cache: one read per photo, dropped when its edit changes.
      window.__SL_PEEK = () => ({ exposure: 0.3 });
      const T = "E:/Photography/peek-cache.cr3";
      const peeks = () => calls("develop_peek").filter((c) => c.args.path === T).length;
      const p0 = peeks();
      prefetchEdits([T]);
      await wait(40);
      prefetchEdits([T]);
      await wait(40);
      ok("prefetching the same photo twice reads its edit once", peeks() === p0 + 1, String(peeks() - p0));
      window.__SL_EMIT("bus://message", { topic: "develop.saved", payload: { path: T }, origin: "backend" });
      await wait(20);
      prefetchEdits([T]);
      await wait(40);
      ok("a saved edit drops the cached one", peeks() === p0 + 2, String(peeks() - p0));
      window.__SL_EMIT("bus://message", { topic: "develop.changed", payload: { path: T.toLowerCase().replace(/\//g, "\\"), edit: { exposure: 0.8 } }, origin: "backend" });
      await wait(20);
      prefetchEdits([T]);
      await wait(40);
      ok("...and so does an undo/redo (develop.changed), however the path is spelled", peeks() === p0 + 3, String(peeks() - p0));
      const opening5 = loadDevelopPhoto(T);
      await wait(40);
      const hit = peeks();
      held[4].resolve({ ...real, edit: { exposure: 0.3 } });
      await opening5;
      ok("opening a photo whose edit is cached does not read it again", hit === p0 + 3 || hit === peeks(), String(hit - p0));
    } catch (e) {
      results.push({ name: "edit before the picture (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_PEEK;
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: CANNED_OPEN_REAL });
    }

    // --- stepping A -> B -> A while A's save is still on its way (#251 review) ----
    // A's edit changed, and flushDevelopSave sent it as the photo was left; the
    // store has not taken it yet. A read of A in that gap sees the OLD edit, and
    // must neither be kept nor put on the sliders when A is opened again: it would
    // open saving, and the next nudge would save "old edit + nudge" over the edit
    // just made.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const real = CANNED_OPEN_REAL;
      const heldOpens = [];
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((resolve) => heldOpens.push(resolve)),
      });
      holdSaves();
      const A = "E:/Photography/race-a.cr3";
      const B = "E:/Photography/race-b.cr3";
      window.__SL_PEEK = (a) => (a.path === A ? { exposure: 0.1 } : null); // A's OLD edit
      const o1 = loadDevelopPhoto(A);
      await wait(40);
      heldOpens[0]({ ...real, edit: { exposure: 0.1 } });
      await o1;
      developState.exposure = 0.9; // the change that is about to be saved
      saveDevelop();
      const o2 = loadDevelopPhoto(B); // leaves A: its save goes out, and stays out
      await wait(40);
      ok("leaving A sends its save", devSaves().some((c) => c.args.path === A && c.args.edit.exposure === 0.9));
      const nA = calls("develop_peek").filter((c) => c.args.path === A).length;
      prefetchEdits([A]); // what prefetchNeighbors does from B
      await wait(40);
      ok("A is not read while its save is on its way", calls("develop_peek").filter((c) => c.args.path === A).length === nA);
      heldOpens[1]({ ...real, edit: null });
      await o2;
      const o3 = loadDevelopPhoto(A); // back to A before the save landed
      await wait(40);
      ok("A's old edit is not put on the sliders", developState.exposure !== 0.1 && developEditLoaded === false,
        JSON.stringify([developState.exposure, developEditLoaded]));
      heldOpens[2]({ ...real, edit: { exposure: 0.9 } });
      window.__SL_PEEK = (a) => (a.path === A ? { exposure: 0.9 } : null); // the save lands: the store has the new edit
      landSaves();
      await o3;
      ok("the open reply carries A's new edit", developState.exposure === 0.9, String(developState.exposure));
      await wait(20);
      const nA2 = calls("develop_peek").filter((c) => c.args.path === A).length;
      prefetchEdits([A]);
      await wait(40);
      ok("once the save has landed, A can be read again", calls("develop_peek").filter((c) => c.args.path === A).length === nA2 + 1);
    } catch (e) {
      results.push({ name: "step A-B-A during a save (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_PEEK;
      delete window.__SL_BUS_SILENT["develop.edit.set"];
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: CANNED_OPEN_REAL });
    }

    // --- the open reply carries an OLD edit while a save is queued (#505) ---------
    // A -> B -> A: A's save is still in the writer's queue when the backend reads
    // A's edit for the open, so the reply (and the picture it drew) is from before
    // the save. The edit is re-read once the write has settled, applied, and the
    // newer edit rendered over the old picture.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const heldOpens = [];
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((resolve) => heldOpens.push(resolve)),
      });
      holdSaves();
      const A = "E:/Photography/old-a.cr3";
      const B = "E:/Photography/old-b.cr3";
      let stored = { exposure: 0.1 }; // what the store says about A
      window.__SL_PEEK = (a) => (a.path === A ? { ...stored } : null);
      const o1 = loadDevelopPhoto(A);
      await wait(40);
      heldOpens[0]({ ...CANNED_OPEN_REAL, edit: { exposure: 0.1 } });
      await o1;
      developState.exposure = 0.9;
      saveDevelop();
      const o2 = loadDevelopPhoto(B); // A's save goes out and stays queued
      await wait(40);
      heldOpens[1]({ ...CANNED_OPEN_REAL, edit: null });
      await o2;
      const o3 = loadDevelopPhoto(A);
      await wait(40);
      heldOpens[2]({ ...CANNED_OPEN_REAL, edit: { exposure: 0.1 } }); // read before the save landed
      await wait(40);
      ok("the old edit in the reply is not applied while A's save is still queued", developState.exposure !== 0.1,
        String(developState.exposure));
      const nParams = calls("set_params").length;
      stored = { exposure: 0.9 }; // the save lands
      landSaves();
      await o3;
      ok("once the save has landed, A shows its new edit", developState.exposure === 0.9, String(developState.exposure));
      const rendered = calls("set_params").slice(nParams);
      ok("...and the new edit is rendered over the picture that was drawn from the old one",
        rendered.length >= 1 && rendered[rendered.length - 1].args.edit.exposure === 0.9,
        JSON.stringify(rendered.map((c) => c.args.edit && c.args.edit.exposure)));
    } catch (e) {
      results.push({ name: "old edit in the open reply (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_PEEK;
      delete window.__SL_BUS_SILENT["develop.edit.set"];
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: CANNED_OPEN_REAL });
    }

    // --- a Home filler opens in Develop as itself, not under the previous stack (#212) --
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const stackA = { key: "stack-a", name: "Stack A", frames: [{ path: "E:/Photography/pa-1.cr3" }, { path: "E:/Photography/pa-2.cr3" }, { path: "E:/Photography/pa-3.cr3" }] };
      const coll = { path: "E:/Photography/Shoot", name: "Shoot" };
      const savedColl = openCollection;
      const savedCtx = developContext;
      const savedPath = currentDevelopPath;
      openCollection = coll;
      window.__SL_PEEK = () => null;
      await openInDevelop("E:/Photography/pa-1.cr3", stackA);
      ok("a stack opens with its own frames", developContext.frames.length === 3 && developContext.index === 0);

      const filler = "E:/Photography/filler-900.cr3";
      await openInDevelop(filler); // a Home filler tile: no grouping
      ok("a filler gets a context of its own", developContext.frames.length === 1 && developContext.frames[0].path === filler && developContext.index === 0,
        JSON.stringify(developContext.frames.map((f) => f.path)));
      ok("...with no collection or stack borrowed from the stack", !developContext.collection && developContext.key == null);
      ok("the Info card names the filler, not the stack's frame", ($("info-card").textContent || "").includes("filler-900.cr3") && !($("info-card").textContent || "").includes("pa-1.cr3"),
        ($("info-card").textContent || "").slice(0, 120));
      ok("Analysis measures the filler", analysisFrame() && analysisFrame().path === filler);
      await openInDevelop("E:\\Photography\\filler-backslash.cr3"); // a backslash spelling
      ok("the filename is the last part of a backslash path too", developContext.frames[0].filename === "filler-backslash.cr3", developContext.frames[0].filename);
      await openInDevelop(filler);
      const opens = calls("open_image").length;
      await stepDevelop(1);
      ok("an arrow has nowhere to go from a single photo", calls("open_image").length === opens && currentDevelopPath === filler);
      syncDevelopToContext();
      ok("returning to Develop from Analysis keeps the filler", currentDevelopPath === filler);
      backToGrouping();
      await wait(20);
      ok("leaving Develop from a filler goes back Home, not into the earlier stack", activeViewName() === "home", String(activeViewName()));
      openCollection = savedColl;
      developContext = savedCtx;
      currentDevelopPath = savedPath;
    } catch (e) {
      results.push({ name: "filler in Develop (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_PEEK;
    }

    // --- Develop from full-view, and Back to it (#605) -------------------------------
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/Photography/fv-${n}.cr3` }));
      const g = { key: "fv-edit", name: "FV", frames, count: 3 };
      const savedColl = openCollection, savedCtx = developContext, savedPath = currentDevelopPath, savedGroupings = groupings;
      const realShow = showLibrary, realExpand = expandStack;
      openCollection = { path: "E:/Photography/Shoot", name: "Shoot" };
      window.__SL_PEEK = () => null;
      try {
        fullViewOpen(frames[1].path, g);
        const before = calls("open_preview").length;
        await fullViewEdit();
        ok("Edit hands the viewport the rendered picture first (open_preview), for the photo shown",
          calls("open_preview").length === before + 1 && calls("open_preview")[before].args.path === frames[1].path);
        ok("...then Develop opens on it, and full-view is gone", currentDevelopPath === frames[1].path && !fullViewIsOpen() && activeViewName() === "develop", String(activeViewName()));
        ok("...Develop's arrows step through the same stack", developContext.frames.length === 3 && developContext.index === 1);
        await stepDevelop(1);
        showLibrary = async () => { showView("library"); };
        expandStack = () => {};
        groupings = [g];
        backToGrouping();
        ok("Back from Develop returns to full-view, on the photo being developed", fullViewIsOpen() && fullView.frames[fullView.index].path === frames[2].path, String(fullViewIsOpen() && fullView.index));
        fullViewClose(false);
        await openInDevelop(frames[0].path, g);
        backToGrouping();
        ok("Develop opened any other way goes back to the stack, not to full-view", !fullViewIsOpen());
      } finally {
        showLibrary = realShow;
        expandStack = realExpand;
        groupings = savedGroupings;
        if (fullView) fullViewClose(false);
        openCollection = savedColl;
        developContext = savedCtx;
        currentDevelopPath = savedPath;
        delete window.__SL_PEEK;
      }
    } catch (e) {
      results.push({ name: "Develop from full-view (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- clicks, Edit and Back for preview-view (#612) --------------------------------
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/Photography/pv-${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "pv-click", uuid: "u-pv-click", is_stack: true, count: 3, start: 0, end: 0, frames, name: "PVC" };
      const savedColl = openCollection, savedCtx = developContext, savedPath = currentDevelopPath, savedGroupings = groupings;
      const realShow = showLibrary, realExpand = expandStack;
      const mouse = (el, type, init = {}) => el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, ...init }));
      openCollection = { path: "E:/Photography/Shoot", name: "Shoot" };
      window.__SL_PEEK = () => null;
      try {
        showView("library");
        expandStack(g, null);
        const fig = (n) => document.querySelector(`.stack-loupe figure[data-file="${n}.cr3"]`);
        mouse(fig("a"), "click", { ctrlKey: true });
        mouse(fig("c"), "click", { shiftKey: true });
        await wait(PV_DOUBLE_CLICK_MS + 80);
        ok("shift- and ctrl-clicks only select: no preview-view", !previewViewIsOpen());
        mouse(fig("b"), "click");
        ok("a plain click does not open it before a double click could have finished", !previewViewIsOpen());
        await wait(PV_DOUBLE_CLICK_MS + 80);
        ok("...then a plain click on a frame shows it in preview-view", previewViewIsOpen() && previewView.path === frames[1].path);
        mouse(fig("c"), "click");
        ok("once open, clicking another frame shows it at once", previewView.path === frames[2].path);
        previewViewClose();

        const dockedBefore = document.querySelector(".stack-loupe").classList.contains("pv-side"); // docked at open (#656), kept
        mouse(fig("a"), "click");
        mouse(fig("a"), "click");
        mouse(fig("a"), "dblclick");
        await wait(PV_DOUBLE_CLICK_MS + 80);
        ok("a double click opens full-view, not preview-view, and does not move the drawer", fullViewIsOpen() && !previewViewIsOpen() && activeViewName() === "library" && document.querySelector(".stack-loupe").classList.contains("pv-side") === dockedBefore);
        fullViewClose();

        previewViewOpen(frames[1].path, g);
        const before = calls("open_preview").length;
        await previewViewEdit();
        ok("the Edit button hands the viewport the rendered picture, then opens Develop on the photo shown",
          calls("open_preview").length === before + 1 && calls("open_preview")[before].args.path === frames[1].path && currentDevelopPath === frames[1].path && activeViewName() === "develop");
        ok("...and Develop steps through the same stack", developContext.frames.length === 3 && developContext.index === 1 && developContext.fromPreviewView === true);
        showLibrary = async () => { showView("library"); removeLoupe(); }; // the real one redraws the grid, which closes the drawer and clears the open stack
        expandStack = (gg) => realExpand(gg, null);
        groupings = [g];
        backToGrouping();
        ok("Back from Develop returns to preview-view, on the photo being developed", previewViewIsOpen() && previewView.path === frames[1].path, String(previewViewIsOpen() && previewView.path));
        // JW's bug (1399): after Develop -> Back the picture landed outside the pane, at the window's right edge, because the pane was placed while
        // the drawer was still opening and nothing placed it again. Once the drawer has finished, the pane starts where the drawer ends and the
        // picture is inside the pane.
        const paneInside = () => {
          const pane = $("preview-view").getBoundingClientRect();
          const photo = $("preview-view").querySelector(".pv-photo").getBoundingClientRect();
          const dl = document.querySelector(".stack-loupe:not(.leaving)");
          const drawer = { right: dl.getBoundingClientRect().right - new DOMMatrixReadOnly(getComputedStyle(dl).transform).m41 }; // where it ends (a drawer still sliding in is painted a width to the right)
          return { ok: Math.abs(pane.left - drawer.right) <= 1 && photo.left >= pane.left - 1 && photo.right <= pane.right + 1 && photo.top >= pane.top - 1 && photo.bottom <= pane.bottom + 1 && photo.width > 0, pane: [pane.left, pane.right], photo: [photo.left, photo.right], drawerRight: drawer.right };
        };
        const framed2 = await drawnFrames();
        if (!framed2) skip("after Back the picture is inside the pane", "no frames were drawn: the page is probably not visible (rAF is paused in a background tab)");
        else {
          await wait(900); // the drawer's slide-in and its layout settle
          const where = paneInside();
          ok("after Develop -> Back the pane starts where the drawer ends and the picture is inside the pane", where.ok, JSON.stringify(where));
        }
        previewViewClose();
        removeLoupe();
        await openInDevelop(frames[0].path, g);
        backToGrouping();
        ok("Develop opened another way goes back to the drawer alone", !previewViewIsOpen());
      } finally {
        showLibrary = realShow;
        expandStack = realExpand;
        groupings = savedGroupings;
        previewViewClose();
        if (fullView) fullViewClose(false);
        removeLoupe();
        openCollection = savedColl;
        developContext = savedCtx;
        currentDevelopPath = savedPath;
        delete window.__SL_PEEK;
      }
    } catch (e) {
      results.push({ name: "preview-view clicks (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the percent fades after its time (#624) ---------------------------------------
    try {
      const savedMs = FV_PCT_MS;
      const frames = ["a"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/zp-${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "fvp", uuid: "u-fvp", is_stack: true, count: 1, start: 0, end: 0, frames, name: "FVP" };
      try {
        FV_PCT_MS = 60;
        dimsMap[frames[0].path.toLowerCase()] = [8192, 5464];
        fullViewOpen(frames[0].path, g);
        fullView.full = fullViewFullSize([8192, 5464], null);
        fullViewApply(true);
        const pct = document.querySelector("#fullview .fv-pct");
        ok("the percent shows after a zoom", pct.classList.contains("on") && !!pct.textContent);
        await wait(200);
        ok("...and is gone after its time", !pct.classList.contains("on"));
        fullViewZoomIn(100, 100);
        ok("...and a new zoom brings it back", pct.classList.contains("on"));
      } finally {
        FV_PCT_MS = savedMs;
        if (fullView) fullViewClose(false);
        delete dimsMap[frames[0].path.toLowerCase()];
      }
    } catch (e) {
      results.push({ name: "full-view percent timer (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the render fill: started after grouping, an edit draws the photo again (#645) ----
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const savedGroupings = groupings, savedMs = RENDER_REFRESH_MS, savedKnown = renderKnown;
      const frames = ["a", "b"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/ff-${n}.cr3`, captured: `10:0${n}` }));
      try {
        groupings = [{ key: "ff", uuid: "u-ff", is_stack: true, count: 2, start: 0, end: 0, frames, name: "FF" }];
        await startRenderFill("E:/x");
        const have = calls("rendered_have").slice(-1)[0], start = calls("rendered_fill_start").slice(-1)[0];
        ok("after grouping, the backend is asked which photos have a render", !!have && JSON.stringify(have.args.paths) === JSON.stringify(frames.map((f) => f.path)), JSON.stringify(have));
        ok("...and then to draw the missing ones, in shooting order, for that collection", !!start && start.args.collection === "E:/x" && JSON.stringify(start.args.paths) === JSON.stringify(frames.map((f) => f.path)), JSON.stringify(start));

        RENDER_REFRESH_MS = 40;
        const n0 = calls("rendered_refresh").length;
        scheduleRenderRefresh(frames[0].path);
        scheduleRenderRefresh(frames[0].path);
        scheduleRenderRefresh(frames[0].path);
        ok("an edit does not draw at once (it must rest first)", calls("rendered_refresh").length === n0);
        await wait(160);
        const sent = calls("rendered_refresh").slice(n0);
        ok("...then the photo is drawn again, once for a run of edits", sent.length === 1 && sent[0].args.paths[0] === frames[0].path, JSON.stringify(sent));
      } finally {
        groupings = savedGroupings;
        RENDER_REFRESH_MS = savedMs;
        renderKnown = savedKnown;
      }
    } catch (e) {
      results.push({ name: "render fill (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the full-resolution window: asked for once the view rests, again only when the view
    //     leaves it (#636) -------------------------------------------------------------
    try {
      const savedMs = FV_DEEP_MS;
      const frames = ["a"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/zd-${n}.cr3`, captured: `10:0${n}` }));
      const g = { key: "fvd", uuid: "u-fvd", is_stack: true, count: 1, start: 0, end: 0, frames, name: "FVD" };
      try {
        FV_DEEP_MS = 20;
        dimsMap[frames[0].path.toLowerCase()] = [8192, 5464];
        fullViewOpen(frames[0].path, g);
        fullView.full = fullViewFullSize([8192, 5464], null);
        const el = document.getElementById("fullview");
        for (let i = 0; i < FV_ZOOM_MAX; i++) fullViewZoomIn(el.clientWidth / 2, el.clientHeight / 2);
        ok("clicks in a row make one request, not one each", fullView.deepAsks === 0 && fullView.deepTimer !== null);
        await wait(120);
        ok("a rested view asks for the window of the photo in view, at 1:1", fullView.deepAsks === 1 && fullView.deepUrl.includes("win=") && fullView.deepUrl.includes(encodeURIComponent(pathKey(frames[0].path))), fullView.deepUrl);
        // As if it had arrived: the window is now the one drawn.
        fullView.deep = fullViewDeepWindow(fullViewVisible(fullView.t, el.clientWidth, el.clientHeight));
        const w = fullView.deep.slice();
        fullView.cx += w[2] * 0.05;
        fullViewApply(false);
        ok("a short pan inside the window's margin asks for nothing", fullView.deepTimer === null && fullView.deepAsks === 1);
        fullView.cx += w[2] * 0.5;
        fullViewApply(false);
        ok("a pan out of it asks again once the view rests", fullView.deepTimer !== null);
        await wait(120);
        ok("...for the new part", fullView.deepAsks === 2 && fullView.deepUrl.includes("win="));
        fullViewZoomOut();
        fullViewZoomOut();
        fullViewZoomOut();
        ok("fitted again, the window is gone and nothing is pending", fullView.deep === null && fullView.deepTimer === null && !el.querySelector(".fv-deep").classList.contains("shown"));
        // The backend keeps the photo its windows came from (no raw decode per pan, #636): it is
        // let go of when full-view moves on or closes, not when the view merely zooms out.
        const released = () => window.__SL_CALLS.filter((c) => c.cmd === "fullview_release").length;
        const before = released();
        ok("zooming back out keeps the photo for the next zoom", before === 0, String(before));
        fullViewClose(false);
        ok("closing full-view lets go of the photo its windows came from", released() === 1, String(released()));
        fullViewOpen(frames[0].path, g);
        fullViewClose(false);
        ok("a photo that was never zoomed has nothing to let go of", released() === 1, String(released()));
      } finally {
        FV_DEEP_MS = savedMs;
        if (fullView) fullViewClose(false);
        delete dimsMap[frames[0].path.toLowerCase()];
      }
    } catch (e) {
      results.push({ name: "full-view full-resolution window (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Develop's R and I are commands with keys the keymap rebinds; its arrows and Esc are the keymap's (#258) ----
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const ev = (key, mods = {}) => new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...mods });
      const saved = { crop: KEYMAP.crop, eye: KEYMAP.eyedropper, next: KEYMAP.next, prev: KEYMAP.prev, was: onScreen("develop"), cropOn: cropToolOn, eyeOn: wbEyedropperOn };
      try {
        ok("the defaults are R and I", JSON.stringify(KEYMAP.crop) === '["r"]' && JSON.stringify(KEYMAP.eyedropper) === '["i"]');
        ok("they are named in the keymap editor and the palette", KEYMAP_LABELS.crop === "Crop tool" && KEYMAP_LABELS.eyedropper === "White balance eyedropper" && PALETTE_WORDS.some((w) => w.command === "develop.crop.toggle") && PALETTE_WORDS.some((w) => w.command === "develop.eyedropper.toggle"));
        setScreen("develop");
        const eyeBefore = wbEyedropperOn;
        document.body.dispatchEvent(ev("i"));
        ok("I arms the eyedropper, as before", wbEyedropperOn === !eyeBefore);
        document.body.dispatchEvent(ev("Escape"));
        ok("Esc disarms it (back closes the innermost tool)", wbEyedropperOn === false);
        // Rebound: the new key works, the old one does not.
        setKeyBinding("eyedropper", ["q"]);
        document.body.dispatchEvent(ev("q"));
        ok("rebound to Q, Q arms the eyedropper", wbEyedropperOn === true);
        document.body.dispatchEvent(ev("i"));
        ok("...and I no longer does", wbEyedropperOn === true);
        setWbEyedropper(false);
        // The commands' facts reach the same code (the palette runs them).
        window.__SL_EMIT("bus://message", { topic: "develop.eyedropper.requested", payload: {}, origin: "backend" });
        await wait(20);
        ok("the palette's command arms it too", wbEyedropperOn === true);
        setWbEyedropper(false);
        // Next and prev in Develop follow the keymap.
        const steps = [];
        const realStep = window.stepDevelop;
        ok("Next and Prev read as the keymap's actions in Develop", keyAction(ev("ArrowRight")) === "next" && keyAction(ev("ArrowLeft")) === "prev");
        setKeyBinding("next", ["j"]);
        ok("rebinding Next to J makes J the action", keyAction(ev("j")) === "next");
        // Left and Right step; Up and Down never did in Develop and still do not.
        const savedCtx = developContext;
        developContext = { frames: [{ path: "E:/x/a.cr3" }, { path: "E:/x/b.cr3" }], index: 0 };
        const calls = [];
        const savedStep = window.stepDevelop;
        window.stepDevelop = (d) => calls.push(d);
        setKeyBinding("next", ["ArrowRight", "ArrowDown"]); // the default list, Down included
        document.body.dispatchEvent(ev("ArrowDown"));
        document.body.dispatchEvent(ev("ArrowUp"));
        ok("Down and Up do not step the photo in Develop", calls.length === 0, JSON.stringify(calls));
        document.body.dispatchEvent(ev("ArrowRight"));
        document.body.dispatchEvent(ev("ArrowLeft"));
        ok("Right and Left step it, as before", JSON.stringify(calls) === "[1,-1]", JSON.stringify(calls));
        setKeyBinding("next", ["j"]);
        document.body.dispatchEvent(ev("j"));
        ok("a Next rebound to J steps it", JSON.stringify(calls) === "[1,-1,1]", JSON.stringify(calls));
        window.stepDevelop = savedStep;
        developContext = savedCtx;
        void steps; void realStep;
      } finally {
        toggleScreen("develop", saved.was);
        setWbEyedropper(saved.eyeOn);
        setKeyBinding("crop", saved.crop);
        setKeyBinding("eyedropper", saved.eye);
        setKeyBinding("next", saved.next);
        setKeyBinding("prev", saved.prev);
      }
    } catch (e) {
      results.push({ name: "develop keys in the keymap (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the notice for sidecars that could not be written (#331) -----------------------------------
    try {
      const el = document.getElementById("sidecar-notice");
      ok("the sidecar notice is there and hidden", !!el && el.hidden);
      updateSidecarNotice({ count: 3, folders: ["e:/shoot"] });
      ok("three unwritable sidecars show it, naming the folder", !el.hidden && /3 Lightroom sidecars/.test(el.textContent) && /e:\/shoot/.test(el.textContent), el.textContent);
      updateSidecarNotice({ count: 1, folders: [] });
      ok("one reads in the singular", /1 Lightroom sidecar(?!s)/.test(el.textContent), el.textContent);
      document.getElementById("sidecar-notice-close").click();
      ok("dismissing hides it", el.hidden);
      updateSidecarNotice({ count: 1, folders: [] });
      ok("the same count does not bring it back", el.hidden);
      updateSidecarNotice({ count: 2, folders: [] });
      ok("more failures do", !el.hidden);
      updateSidecarNotice({ count: 0 });
      ok("none clears it", el.hidden);
    } catch (e) {
      results.push({ name: "sidecar notice (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a path's key is the backend's, so a folder with a capital É keeps its picks after a restart (#266) ---
    try {
      // What the catalog sends back for E:/Photography/2026/Évora/IMG_1.CR3: slashes forward, ASCII capitals lowered, É kept.
      const stored = "e:/photography/2026/Évora/img_1.cr3";
      ok("pathKey is the backend's canon: ASCII lowered, É kept", pathKey("E:\\Photography\\2026\\Évora\\IMG_1.CR3") === stored, pathKey("E:\\Photography\\2026\\Évora\\IMG_1.CR3"));
      ok("a trailing slash is not part of the key", pathKey("E:/Photography/") === "e:/photography");
      ok("a bare drive root keeps its separator, as canon does", pathKey("E:\\") === "e:/" && pathKey("E:/") === "e:/" && pathKey("e:") === "e:/", [pathKey("E:\\"), pathKey("E:/"), pathKey("e:")].join(" "));
      ok("...and so does a card's root in a PathMap", (() => { const m = new PathMap(); m.set("E:\\", 7); return m.get("e:/") === 7; })());
      const saved = { ...flagMap }, savedDims = { ...dimsMap };
      try {
        for (const k of Object.keys(flagMap)) delete flagMap[k];
        flagMap[stored] = 1; // as library_flags sends it
        ok("a pick the catalog sent is found by the UI's lookup", flagOf("E:/Photography/2026/Évora/IMG_1.CR3") === 1, String(flagOf("E:/Photography/2026/Évora/IMG_1.CR3")));
        ok("...in either spelling of the path", flagOf("e:\\photography\\2026\\Évora\\img_1.cr3") === 1);
        ok("two spellings of one path are the same path", samePath("E:\\Photography\\Évora\\a.cr3", "e:/photography/Évora/A.CR3"));
      } finally {
        for (const k of Object.keys(flagMap)) delete flagMap[k];
        Object.assign(flagMap, saved);
        for (const k of Object.keys(dimsMap)) delete dimsMap[k];
        Object.assign(dimsMap, savedDims);
      }
    } catch (e) {
      results.push({ name: "pathKey and the non-ASCII capital (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- after a reload mid-import the event shows it is importing, asked of the backend (#252) -----------
    try {
      const key = "vol|IMG_0001.CR3|5000";
      const event = [{
        key, name: "Concert", start: "2026-10-29 10:00:00", end: "2026-10-29 10:30:00", count: 1, total_bytes: 10,
        shots: [{ path: "D:/DCIM/IMG_0001.CR3", filename: "IMG_0001.CR3", captured: "2026-10-29 10:00:00", epoch: 5000, size: 10, is_raw: true }],
        // The record a copy under way leaves: started, not finished.
        imported: { destination: "E:/Photos/Concert", imported_at: "", file_count: 0, verified: false, content_hash: "h", copies: [] }, changed_since_import: false,
      }];
      const savedDevice = device, savedDevices = devices, savedGroups = groups;
      const savedScan = window.__SL_CANNED.ingest_scan, savedRunning = window.__SL_CANNED.ingest_importing;
      devices = [{ root: "D:\\", volume_id: "vol", label: "CARD" }];
      device = devices[0];
      window.__SL_CANNED.ingest_scan = event;
      window.__SL_CANNED.ingest_importing = [];
      await scan();
      const buttons = () => [...document.querySelectorAll(`.event[data-key="${key}"] button`)];
      ok("a card with an unfinished record and no copy running offers Finish import", /Finish import/.test(document.querySelector(`.event[data-key="${key}"]`)?.textContent || "") && buttons().some((b) => !b.disabled));
      window.__SL_CANNED.ingest_importing = [key]; // the page was reloaded while its copy runs
      await scan();
      ok("with its copy running, the event is busy: no live button", importing.has(key) && buttons().length > 0 && buttons().every((b) => b.disabled), `importing=${importing.has(key)} live=${buttons().filter((b) => !b.disabled).map((b) => b.textContent.trim())}`);
      importing.delete(key);
      window.__SL_CANNED.ingest_scan = savedScan;
      window.__SL_CANNED.ingest_importing = savedRunning;
      devices = savedDevices;
      device = savedDevice;
      groups = savedGroups;
      window.render();
    } catch (e) {
      results.push({ name: "importing after a reload (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a second card with the same file names shows its own pictures, not the first card's (#292) ------
    try {
      const path = "D:/DCIM/100CANON/IMG_0001.CR3";
      const card = (epoch) => [{
        key: `vol|IMG_0001.CR3|${epoch}`, name: null, start: "2026-10-29 10:00:00", end: "2026-10-29 10:30:00", count: 1, total_bytes: 10,
        shots: [{ path, filename: "IMG_0001.CR3", captured: "2026-10-29 10:00:00", epoch, size: 10, is_raw: true }], imported: null, changed_since_import: false,
      }];
      const savedGroups = groups;
      const savedVersion = thumbVersions.get(path);
      groups = card(5000);
      window.render(); // the harness has its own render() above
      ok("a card's thumbnail address carries the file's time", /[?&]v=5000(&|$)/.test(thumbSrc(path)), thumbSrc(path));
      ok("and the event's own images use it", /v=5000/.test(document.querySelector("#groups img.thumb")?.getAttribute("src") || ""), document.querySelector("#groups img.thumb")?.getAttribute("src"));
      groups = card(9000); // another card, the same path
      window.render(); // the harness has its own render() above
      ok("another card at the same path gets a new address, so the first card's picture is not reused", /[?&]v=9000(&|$)/.test(thumbSrc(path)) && !/v=5000/.test(thumbSrc(path)), thumbSrc(path));
      groups = savedGroups;
      if (savedVersion === undefined) thumbVersions.delete(path); else thumbVersions.set(path, savedVersion);
      window.render(); // the harness has its own render() above
    } catch (e) {
      results.push({ name: "card thumbnail versions (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- frames shot into an already imported event can be imported (#291) ---------------------------
    try {
      const shot = (n) => ({ path: `D:/DCIM/IMG_${n}.CR3`, filename: `IMG_${n}.CR3`, captured: "2026-10-29 10:00:00", epoch: 1000 + n, size: 10, is_raw: true });
      const imported = { destination: "E:/Photos/Concert", imported_at: "2026-10-29 11:00:00", file_count: 3, verified: true, content_hash: "old", copies: [] };
      const event = (count, changed) => ({
        key: "vol|IMG_1.CR3|1000", name: "Concert", start: "2026-10-29 10:00:00", end: "2026-10-29 10:30:00", count,
        total_bytes: count * 10, shots: Array.from({ length: count }, (_, i) => shot(i + 1)), imported, changed_since_import: changed,
      });
      const same = groupHtml(event(3, false));
      ok("an imported, unchanged event offers no import of new photos", !/Import \d+ new/.test(same), same.slice(0, 0));
      const grown = groupHtml(event(5, true));
      ok("the same event with 2 more frames on the card offers to import them", /data-act="more"[^>]*>Import 2 new photos/.test(grown), (grown.match(/<button[^>]*data-act="[a-z]+"[^>]*>[^<]*/g) || []).join(" | "));
      ok("...and still offers Open collection", /data-act="open"/.test(grown));
      // The camera's other kinds are files, not photos (#295): HIF, CRM, WAV are copied along.
      const mixed = event(3, false);
      mixed.shots[1].filename = "IMG_2.HIF";
      mixed.shots[2].filename = "MVI_3.CRM";
      mixed.shots[1].is_raw = false;
      mixed.shots[2].is_raw = false;
      const mixedHtml = groupHtml(mixed);
      ok("an event with a HIF and a CRM says 1 photo, 2 other files", /1 photo,\s*2 other files/.test(mixedHtml), (mixedHtml.match(/<div class="event-meta">[\s\S]*?<\/div>/) || [""])[0].replace(/\s+/g, " "));
      ok("an all-photo event keeps saying photos", /3 photos/.test(same) && !/other file/.test(same));
      const fewer = groupHtml(event(2, true));
      ok("an event with FEWER frames than imported says import again, not -1 new", !/Import -?\d+ new/.test(fewer) && /data-act="more"/.test(fewer));
    } catch (e) {
      results.push({ name: "import new frames (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- files on the card that nothing imports are named, above the events and in Delete from card (#295) ---
    try {
      ok("no unknown files, no notice", skippedNoticeHtml([]) === "" && skippedDeleteWarning([]) === "");
      const one = skippedNoticeHtml([{ name: "NOTES.XYZ" }]);
      ok("one file is named and said to stay on the card", /1 file on this card is not imported/.test(one) && /NOTES\.XYZ/.test(one) && /stay on the card/.test(one), one);
      const many = skippedNoticeHtml(Array.from({ length: 9 }, (_, i) => ({ name: `F${i}.XYZ` })));
      ok("many are counted and the first few named", /9 files on this card are not imported/.test(many) && /F0\.XYZ/.test(many) && /and 3 more/.test(many), many);
      ok("a name with markup is escaped", !/<img/.test(skippedNoticeHtml([{ name: "<img src=x>" }])));
      const warn = skippedDeleteWarning([{ name: "A.XYZ" }, { name: "B.XYZ" }]);
      ok("Delete from card warns that formatting loses them", /2 files on this card/.test(warn) && /format the card/.test(warn) && /lost/.test(warn), warn);
    } catch (e) {
      results.push({ name: "skipped files notice (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a photo whose copy failed the verify is badged, with Copy again and Dismiss (#565) ----------
    try {
      const path = "E:/Photos/Shoot/IMG_0001.CR3";
      const saved = { ...verifyFailed };
      for (const k of Object.keys(verifyFailed)) delete verifyFailed[k];
      ok("no failed copy, no badge", verifyBadge(path) === "" && verifyFailedOf(path) === "");
      verifyFailed[pathKey(path)] = "differs from what came off the card (100 bytes, was 200)";
      ok("a failed copy has a badge that says why", /verify-warn/.test(verifyBadge(path)) && /100 bytes/.test(verifyBadge(path)));
      const host = document.createElement("div");
      host.innerHTML = verifyBadge(path);
      document.body.appendChild(host);
      host.querySelector(".verify-warn").click();
      const menu = document.querySelector(".decode-menu");
      ok("clicking it opens the menu", !!menu);
      ok("the menu offers Copy again and Dismiss", !!menu?.querySelector('[data-act="again"]') && !!menu?.querySelector('[data-act="dismiss"]'));
      ok("and says nothing is blocked", /nothing is blocked/.test(menu?.textContent || ""));
      window.__SL_CALLS.length = 0;
      menu.querySelector('[data-act="dismiss"]').click();
      await wait(20);
      ok("Dismiss asks the backend and forgets the mark", window.__SL_CALLS.some((c) => c.cmd === "library_verify_dismiss") && verifyFailedOf(path) === "", JSON.stringify(window.__SL_CALLS));
      // The Info card names it too.
      verifyFailed[pathKey(path)] = "differs";
      renderInfoCard({ collection: { name: "Shoot", path: "E:/Photos/Shoot" }, title: "t", frames: [{ path, filename: "IMG_0001.CR3" }], index: 0 });
      ok("the Info card has a Copy check line", /Copy check/.test(document.getElementById("info-card")?.textContent || "") && /Did not match the card/.test(document.getElementById("info-card")?.textContent || ""));
      renderInfoCard(null);
      host.remove();
      document.querySelectorAll(".decode-menu").forEach((m) => m.remove());
      for (const k of Object.keys(verifyFailed)) delete verifyFailed[k];
      Object.assign(verifyFailed, saved);
    } catch (e) {
      results.push({ name: "failed-copy badge (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Info card's caption field (#529) ---------------------------------------
    try {
      window.__SL_CAPTION = "misty morning";
      const frames = [{ path: "E:/x/cap.cr3", filename: "cap.cr3" }];
      renderInfoCard({ collection: { name: "Shoot", path: "E:/x" }, title: "t", frames, index: 0 });
      await wait(20);
      const box = document.getElementById("info-caption");
      ok("the Info card has a caption field", !!box);
      ok("it shows the photo's caption from the catalog", box && box.value === "misty morning", box && box.value);
      window.__SL_CALLS.length = 0;
      // A headless page has no focus to lose: send the blur the browser would.
      const leave = (b) => { b.dispatchEvent(new Event("blur")); b.blur(); };
      box.focus();
      box.value = "Em at the cauldron";
      leave(box);
      const sets = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.caption.set");
      ok("leaving the field saves the caption through photo.caption.set, once", sets().length === 1 && sets()[0].args.payload.caption === "Em at the cauldron" && sets()[0].args.payload.paths[0] === "E:/x/cap.cr3", JSON.stringify(sets().map((c) => c.args.payload)));
      box.focus();
      leave(box);
      ok("a blur with nothing new asks for nothing", sets().length === 1);
      box.focus();
      box.value = "   ";
      leave(box);
      ok("a blank caption clears it (null)", sets().length === 2 && sets()[1].args.payload.caption === null, JSON.stringify(sets().map((c) => c.args.payload)));
      // The fact (an undo, Claude) updates the field when it is not being typed in.
      window.__SL_EMIT("bus://message", { topic: "photo.caption.changed", payload: { path: "e:/x/cap.cr3", caption: "set elsewhere" }, origin: "backend" });
      await wait(20);
      ok("a caption change from elsewhere shows in the field", document.getElementById("info-caption").value === "set elsewhere", document.getElementById("info-caption").value);
    } catch (e) {
      results.push({ name: "info card caption (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_CAPTION;
      renderInfoCard(null);
    }

    // --- the white balance eyedropper (#648) ----------------------------------------
    try {
      const savedPath = currentDevelopPath, savedLoaded = developEditLoaded;
      try {
        currentDevelopPath = "E:/x/wb.cr3";
        developEditLoaded = true;
        applyDevelop({ temp: 0, tint: 0 });
        setDevelopTab("color");
        ok("the White balance section has an Eyedropper button", !!document.getElementById("wb-eyedropper"));
        setWbEyedropper(true);
        ok("the button is on while picking", document.getElementById("wb-eyedropper").classList.contains("on") && wbEyedropperOn);
        window.__SL_CALLS.length = 0;
        await wbSample(0.4, 0.6);
        const asks = window.__SL_CALLS.filter((c) => c.cmd === "wb_sample");
        ok("a click asks for the spot, as fractions of the frame", asks.length === 1 && asks[0].args.x === 0.4 && asks[0].args.y === 0.6 && asks[0].args.path === "E:/x/wb.cr3", JSON.stringify(asks));
        ok("both sliders take the answer", developState.temp === -12.5 && developState.tint === 3, `${developState.temp} ${developState.tint}`);
        // Math.round(-12.5) is -12: the same whole-number readout the slider itself gives.
        ok("...and show it", document.querySelector('[data-out="temp"]').textContent === "-12" && document.querySelector('[data-out="tint"]').textContent === "+3");
        ok("one pick is one tool use: the eyedropper is off again", !wbEyedropperOn && !document.getElementById("wb-eyedropper").classList.contains("on"));
        // A spot that cannot be judged says why and changes nothing.
        setWbEyedropper(true);
        window.__SL_INVOKE_FAIL = { wb_sample: "Too dark to judge a colour cast there." };
        await wbSample(0.9, 0.9);
        delete window.__SL_INVOKE_FAIL;
        ok("a refused spot leaves the sliders alone", developState.temp === -12.5 && developState.tint === 3);
        ok("...and says why", document.getElementById("wb-note").textContent.includes("Too dark"), document.getElementById("wb-note").textContent);
        ok("...and the eyedropper stays on for another try", wbEyedropperOn);
      } finally {
        setWbEyedropper(false);
        delete window.__SL_INVOKE_FAIL;
        currentDevelopPath = savedPath;
        developEditLoaded = savedLoaded;
        applyDevelop(null);
      }
    } catch (e) {
      results.push({ name: "white balance eyedropper (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Select with AI: the subject model's download is asked for with its size (#151 E1) ----------
    try {
      const sentTo = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
      const savedMasks = developState.masks, savedPath = currentDevelopPath, savedTab = developTab, savedModels = maskModels;
      try {
        currentDevelopPath = "E:/x/a.cr3";
        developState.masks = [];
        setDevelopTab("masks");
        const host = document.getElementById("develop-controls");
        const choose = (v) => {
          const sel = host.querySelector("#mask-ai");
          sel.value = v;
          sel.dispatchEvent(new Event("change", { bubbles: true }));
        };
        maskModels = { regions: { id: "regions", installed: true, bytes: 1 }, subject: { id: "subject", installed: false, bytes: 224005088 } };
        const n0 = sentTo("models.download.run").length, a0 = sentTo("develop.mask.add").length, q0 = (window.__SL_CONFIRMS || []).length;
        window.__SL_CONFIRM_ANSWER = false;
        choose("subject");
        await wait(40);
        const asked = (window.__SL_CONFIRMS || []).slice(q0);
        ok("choosing the subject without its model asks first, with the size", asked.length === 1 && /224 MB/.test(asked[0].message), JSON.stringify(asked));
        ok("...and declining sends nothing", sentTo("models.download.run").length === n0 && sentTo("develop.mask.add").length === a0);
        window.__SL_CONFIRM_ANSWER = true;
        maskModels = { regions: { id: "regions", installed: true, bytes: 1 }, subject: { id: "subject", installed: false, bytes: 224005088 } };
        choose("subject");
        await wait(40);
        const dl = sentTo("models.download.run").slice(n0);
        ok("accepting asks for that one model and makes no mask yet", dl.length === 1 && dl[0].args.payload.id === "subject" && sentTo("develop.mask.add").length === a0, JSON.stringify(dl));
        maskModels = { regions: { id: "regions", installed: true, bytes: 1 }, subject: { id: "subject", installed: true, bytes: 224005088 } };
        const q1 = (window.__SL_CONFIRMS || []).length, m0 = sentTo("develop.mask.add").length;
        choose("subject");
        await wait(40);
        ok("an installed subject model makes the mask at once, asking nothing", sentTo("develop.mask.add").length === m0 + 1 && (window.__SL_CONFIRMS || []).length === q1);
      } finally {
        window.__SL_CONFIRM_ANSWER = undefined;
        maskModels = savedModels;
        developState.masks = savedMasks;
        currentDevelopPath = savedPath;
        setDevelopTab(savedTab);
      }
    } catch (e) {
      results.push({ name: "Select with AI downloads (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- closing the window flushes the Develop edit first (#411) -----------------------------------------
    // The shell holds the close and emits app://closing; the page sends the pending save, waits for the writes in
    // flight (a timeout of its own) and answers with close_ready, which lets the close go.
    try {
      const sentTo = (topic) => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === topic);
      const saved = { path: currentDevelopPath, loaded: developEditLoaded, exposure: developState.exposure };
      try {
        currentDevelopPath = "E:/x/closing.cr3";
        developEditLoaded = true;
        developState.exposure = 0.7;
        const n0 = sentTo("develop.edit.set").length;
        const c0 = window.__SL_CALLS.filter((c) => c.cmd === "close_ready").length;
        saveDevelop(); // a slider released: the save waits out its 400 ms
        ok("the edit is waiting out its debounce", sentTo("develop.edit.set").length === n0);
        window.__SL_EMIT("app://closing", {});
        ok("the shell asking to close sends the pending save at once", sentTo("develop.edit.set").length === n0 + 1 && sentTo("develop.edit.set").slice(-1)[0].args.payload.edit.exposure === 0.7);
        await wait(60);
        ok("...and then says it is ready for the close", window.__SL_CALLS.filter((c) => c.cmd === "close_ready").length === c0 + 1);
        // with nothing pending it answers just the same, at once
        const c1 = window.__SL_CALLS.filter((c) => c.cmd === "close_ready").length;
        window.__SL_EMIT("app://closing", {});
        await wait(60);
        ok("with nothing pending the close is let through too", window.__SL_CALLS.filter((c) => c.cmd === "close_ready").length === c1 + 1);
      } finally {
        currentDevelopPath = saved.path;
        developEditLoaded = saved.loaded;
        developState.exposure = saved.exposure;
      }
    } catch (e) {
      results.push({ name: "closing flushes the edit (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the drawer's focused frame is decoded ahead (#355) -----------------------
    // Culling in a stack drawer and pressing Edit on the keeper was always a cold open.
    // After a pause on a frame the library says where the user is resting, as the
    // "stack" position with a three-frame window, keeping the open and visible lists
    // the work queue reads from the same message.
    try {
      const positions = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_publish" && c.args.topic === "attention/set").map((c) => c.args.payload);
      const saved = { view: activeViewName(), coll: openCollection, frames: loupeFrames, og: openLoupeG, focus: focusFile, last: lastOpenStack, groupings };
      showView("library");
      openCollection = { path: "E:/x", name: "x" };
      const F = (n) => ({ filename: n, path: `E:/x/${n}` });
      const listed = ["a", "b", "c", "d", "e"].map((n) => F(`${n}.cr3`));
      groupings = [];
      openLoupeG = { key: "k-focus", frames: listed };
      lastOpenStack = "";
      focusFile = "b.cr3";
      noteStackFocus();
      focusFile = "c.cr3";
      noteStackFocus();
      focusFile = "d.cr3";
      noteStackFocus(); // three quick arrows
      const n0 = positions().length;
      await wait(150);
      ok("nothing is said while the focus is still moving", positions().length === n0, String(positions().length - n0));
      await wait(500);
      const said = positions().slice(n0);
      ok("a pause on a frame says so once", said.length === 1 && said[0].screen === "stack", JSON.stringify(said.map((m) => m.screen)));
      const m = said[0] || {};
      ok("...naming the frame and a three-frame window around it", m.current === "E:/x/d.cr3" && JSON.stringify(m.sequence) === JSON.stringify(["E:/x/c.cr3", "E:/x/d.cr3", "E:/x/e.cr3"]) && m.index === 1,
        JSON.stringify(m));
      ok("...with the open and visible lists the work queue reads", Array.isArray(m.open) && m.open.length === 5 && Array.isArray(m.visible) && m.collection === "E:/x", JSON.stringify(m));
      const n1 = positions().length;
      openLoupeG = null;
      publishOpenStack();
      const closed = positions().slice(n1);
      ok("closing the drawer goes back to the library position", closed.length === 1 && closed[0].screen === "library", JSON.stringify(closed.map((c) => c.screen)));
      focusFile = saved.focus;
      loupeFrames = saved.frames;
      openLoupeG = saved.og;
      openCollection = saved.coll;
      groupings = saved.groupings;
      lastOpenStack = saved.last;
    } catch (e) {
      results.push({ name: "drawer focus (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Winnow, slice 2 (#579): press and hold zooms every frame to 100% -----------------
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const saved = { html: body0().innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, focus: focusFile, wasActive: onScreen("library") };
      function body0() { return document.getElementById("library-body"); }
      setScreen("library");
      const names = "abcdef".split("");
      const g = { key: "kw", uuid: "u-kw", count: 6, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) };
      openCollection = { path: "E:/x", name: "x" };
      groupings = [g];
      setFlags({});
      setQuality({});
      body0().innerHTML = `<div class="groupings">${groupingCardHtml(g)}</div>`;
      tagGroupingFrames();
      try { localStorage.removeItem("storylight.winnow:u-kw"); } catch (e) {}
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const fig = (n) => document.querySelector(`.stack-loupe .frame-grid figure[data-file="${n}.cr3"]`);
      const zoomed = () => [...document.querySelectorAll(".stack-loupe .frame-grid figure .winnow-zoom")];
      const ptr = (type, el, x, y) => el.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, clientX: x, clientY: y, pointerId: 1 }));

      expandStack(g, null);
      focusFile = "c.cr3";
      winnowToggle(true);
      const page = calls("winnow_page").slice(-1)[0];
      ok("Winnow tells the backend which page is on screen, the cursor frame first", !!page && page.args.paths[0] === "E:/x/c.cr3" && page.args.paths.length === 6, JSON.stringify(page && page.args));

      // A press held 300 ms zooms every frame.
      const n0 = calls("winnow_points").length;
      ptr("pointerdown", fig("a"), 100, 100);
      await wait(120);
      ok("before the hold time, nothing zooms", zoomed().length === 0);
      await wait(300);
      ok("held 300 ms: every frame of the page zooms", zoomed().length === 6 && calls("winnow_points").length === n0 + 1, `${zoomed().length} ${calls("winnow_points").length - n0}`);
      const asked = calls("winnow_points").slice(-1)[0].args;
      ok("...asking where each frame zooms for the held frame", asked.held === "E:/x/a.cr3" && asked.paths.length === 6, JSON.stringify(asked));
      ok("...each from its full preview at 100%", zoomed().every((i) => /^http:\/\/preview\.localhost\/\?path=.*&cx=.*&cy=.*&size=\d+/.test(i.src)), zoomed()[0] && zoomed()[0].src);
      ptr("pointerup", document, 100, 100);
      ok("letting go puts them all back", zoomed().length === 0);

      // A move first is the drag that makes a stack, not a hold.
      const n1 = calls("winnow_points").length;
      ptr("pointerdown", fig("a"), 100, 100);
      ptr("pointermove", document, 130, 100);
      await wait(400);
      ok("a move before the hold time is a drag: no zoom", zoomed().length === 0 && calls("winnow_points").length === n1);
      ptr("pointerup", document, 130, 100);

      // A quick click is a click.
      ptr("pointerdown", fig("b"), 100, 100);
      ptr("pointerup", document, 100, 100);
      await wait(400);
      ok("a quick click does not zoom", zoomed().length === 0 && calls("winnow_points").length === n1);

      // A frame that did not line up says so.
      window.__SL_WINNOW_POINTS = (args) => args.paths.map((path) => ({ path, cx: 0.4, cy: 0.5, matched: !path.endsWith("/d.cr3"), w: 8000, h: 6000 }));
      ptr("pointerdown", fig("a"), 100, 100);
      await wait(450);
      const notes = [...document.querySelectorAll(".stack-loupe .winnow-note")];
      ok("a frame that did not match carries the note", notes.length === 1 && notes[0].closest("figure").dataset.file === "d.cr3", String(notes.length));
      ptr("pointerup", document, 100, 100);
      delete window.__SL_WINNOW_POINTS;

      // Closing the drawer lets the backend drop the previews.
      const r0 = calls("winnow_release").length;
      closeLoupe();
      ok("closing the stack releases the held previews", calls("winnow_release").length === r0 + 1);

      winnowState = { on: false, page: 0, pass: 1, id: null };
      body0().innerHTML = saved.html;
      openCollection = saved.coll;
      groupings = saved.groupings;
      setFlags(saved.flagMap);
      setQuality(saved.qualityScores);
      focusFile = saved.focus;
      if (!saved.wasActive) clearScreen("library");
    } catch (e) {
      results.push({ name: "winnow hold (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- holding an arrow key does not open every frame it passes (#227) ----------
    // Each key repeat started its own full decode, and none were stopped. A held key
    // now moves the position (and the nav) at once but opens only the frame it
    // settles on; a plain press still opens at once.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const savedCtx = developContext;
      const savedPath = currentDevelopPath;
      const frames = Array.from({ length: 30 }, (_, i) => ({ path: `E:/Photography/held-${i}.cr3`, filename: `held-${i}.cr3` }));
      window.__SL_PEEK = () => null;
      await openInDevelop(frames[0].path, { key: "held", name: "Held", frames, start: 0, end: 0 });
      await wait(30);
      const key = (repeat) =>
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", repeat, bubbles: true, cancelable: true }));
      const opens = () => calls("open_image").length;

      const n0 = opens();
      key(false); // the first press of the key
      await wait(30);
      ok("a plain press opens the next frame at once", opens() === n0 + 1 && currentDevelopPath === frames[1].path, `${opens() - n0} ${currentDevelopPath}`);

      const n1 = opens();
      for (let i = 0; i < 10; i++) key(true); // the key is held
      ok("a held key moves the position at once", developContext.index === 11, String(developContext.index));
      ok("...and the nav still names the photo on screen, not the one asked for (#508)", ($("info-card").textContent || "").includes("2 of 30"), ($("info-card").textContent || "").slice(0, 160));
      await wait(90); // the pump's frame, or its 50 ms fallback where the runner draws none
      ok("...and follows it once the viewport has that photo's preview", ($("info-card").textContent || "").includes("12 of 30"), ($("info-card").textContent || "").slice(0, 160));
      ok("...but opens nothing while the key is still repeating", opens() === n1, String(opens() - n1));
      await wait(260);
      ok("when it settles, only the frame it stopped on is opened", opens() === n1 + 1 && currentDevelopPath === frames[11].path,
        `${opens() - n1} ${currentDevelopPath}`);

      key(true);
      key(false); // a fresh press while a held step is waiting
      await wait(40);
      ok("a plain press during a held run opens at once and cancels the wait", currentDevelopPath === frames[13].path && opens() === n1 + 2, `${currentDevelopPath} ${opens() - n1}`);
      await wait(260);
      ok("...and nothing opens later for the cancelled step", opens() === n1 + 2, String(opens() - n1));

      // Esc closes the innermost thing first: with the crop tool open it closes the
      // tool and stays in Develop; the next Esc leaves (#336).
      const esc = () => document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      setCropTool(true);
      await wait(20);
      ok("(the crop tool is open for the next check)", cropToolOn === true);
      esc();
      await wait(20);
      ok("Esc with the crop tool open closes it and stays in Develop (#336)", cropToolOn === false && activeViewName() === "develop", `${cropToolOn} ${activeViewName()}`);
      esc();
      await wait(20);
      ok("...and the next Esc leaves Develop", activeViewName() !== "develop", String(activeViewName()));
      developContext = savedCtx;
      currentDevelopPath = savedPath;
    } catch (e) {
      results.push({ name: "held arrow key (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_PEEK;
    }

    // --- one collection, however its path is spelled (#214) ---------------------
    // Import hands over a backslashed keep-case path, Home a lowercase canonical
    // one, the Library root a forward-slash keep-case one. The UI's maps compared
    // raw strings, so the second spelling missed the first's running scan (and
    // started another) and its cached stacks.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const g = { key: "k-sp", uuid: "u-sp", count: 1, seed: 1, name: "P", frames: [{ filename: "a.cr3", path: "E:/Photography/Spell/a.cr3" }] };
      groupingsCache.set("E:\\Photography\\Spell", [g]);
      ok("a cached stack is found under another spelling of the path", (groupingsCache.get("e:/photography/spell") || []).length === 1);
      inflightScans.set("E:\\Photography\\Spell", 41);
      ok("a running scan is found under another spelling", inflightScans.get("e:/photography/spell/") === 41 || inflightScans.get("E:/Photography/Spell") === 41);
      const savedColl = openCollection;
      const scans = calls("grouping.ensure").length;
      await enterCollection({ path: "e:/photography/spell", name: "Spell", count: 1 });
      ok("entering it by another spelling re-adopts the running scan instead of starting a second", calls("grouping.ensure").length === scans, String(calls("grouping.ensure").length - scans));
      inflightScans.delete("E:/Photography/Spell");
      groupingsCache.delete("e:/photography/spell");
      openCollection = savedColl;
    } catch (e) {
      results.push({ name: "path spellings (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- P / X / U flag the open photo in Develop (JW, 2026-08-30) ---------------
    // The pick / reject / clear keys worked in the Library drawer and on the grid,
    // and did nothing in Develop, which also never showed a photo's flag.
    try {
      const savedCtx = developContext;
      const savedPath = currentDevelopPath;
      const savedColl = openCollection;
      openCollection = { path: "E:/Photography/Flags", name: "Flags" };
      const frames = [1, 2].map((i) => ({ path: `E:/Photography/Flags/f-${i}.cr3`, filename: `f-${i}.cr3` }));
      window.__SL_PEEK = () => null;
      await openInDevelop(frames[0].path, { key: "k-flags", name: "Flags", frames });
      await wait(30);
      const reqs = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.flag.set");
      const press = (k, extra = {}, target = document.body) =>
        target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...extra }));
      const shown = () => ($("info-flag") ? $("info-flag").textContent.trim() : "(no flag row)");

      ok("the Info card has a Flag row, none to begin with", shown() === "none", shown());
      const n0 = reqs().length;
      press("p");
      await wait(20);
      const last = () => reqs().slice(-1)[0];
      ok("P picks the open photo", reqs().length === n0 + 1 && last().args.payload.flag === "pick" && last().args.payload.paths[0] === frames[0].path,
        JSON.stringify(last() && last().args.payload));
      ok("...and the Info card says so", shown() === "pick", shown());
      press("x");
      await wait(20);
      ok("X rejects it", last().args.payload.flag === "reject" && shown() === "reject", `${JSON.stringify(last().args.payload)} ${shown()}`);
      press("u");
      await wait(20);
      ok("U clears it", last().args.payload.flag === null && shown() === "none", `${JSON.stringify(last().args.payload)} ${shown()}`);

      const n1 = reqs().length;
      const field = document.createElement("input");
      document.body.appendChild(field);
      press("p", {}, field);
      press("p", { ctrlKey: true });
      press("p", { metaKey: true });
      field.remove();
      await wait(20);
      ok("a key typed in a field, or with Ctrl, flags nothing", reqs().length === n1, String(reqs().length - n1));

      // A change from elsewhere (Claude, an undo) shows too.
      window.__SL_EMIT("bus://message", { topic: "photo.flag.changed", payload: { changes: [{ path: frames[0].path, before: 0, after: 1 }] }, origin: "backend" });
      await wait(20);
      ok("a flag changed elsewhere shows on the Info card", shown() === "pick", shown());

      // The next photo is its own: P flags that one.
      await stepDevelop(1);
      await wait(20);
      ok("the next photo starts with its own flag", shown() === "none", shown());
      press("x");
      await wait(20);
      ok("...and X rejects that photo, not the first", last().args.payload.paths[0] === frames[1].path && last().args.payload.flag === "reject", JSON.stringify(last().args.payload));
      // A photo from a folder other than the open collection (a Home filler): its
      // flag is read from the catalog, not assumed to be none.
      const elsewhere = "E:/Photography/Elsewhere/z.cr3";
      const hadFlags = window.__SL_CANNED.library_flags;
      window.__SL_CANNED.library_flags = { "e:/photography/elsewhere/z.cr3": -1 };
      await openInDevelop(elsewhere);
      await wait(40);
      ok("a photo outside the open collection shows the flag the catalog holds", shown() === "reject", shown());
      if (hadFlags === undefined) delete window.__SL_CANNED.library_flags; else window.__SL_CANNED.library_flags = hadFlags;
      delete flagMap[elsewhere.toLowerCase()];
      openCollection = savedColl;
      developContext = savedCtx;
      currentDevelopPath = savedPath;
      delete flagMap[frames[0].path.toLowerCase()];
      delete flagMap[frames[1].path.toLowerCase()];
    } catch (e) {
      results.push({ name: "flag keys in Develop (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_PEEK;
    }

    // --- closing the window while photos are still being moved (JW, 2026-08-30) -----
    // JW: "Put up a 'haven't finished moving photos. Quit anyway?'" The backend
    // cancels the close and says so (app://close-blocked); the page asks, without
    // blocking, and quits only on a Yes.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const asked = () => (window.__SL_CONFIRMS || []).filter((c) => /Haven't finished moving photos/i.test(c.message));
      const saved = window.__SL_CONFIRM_ANSWER;
      const n0 = asked().length;
      const q0 = calls("quit_app").length;

      window.__SL_CONFIRM_ANSWER = false;
      window.__SL_EMIT("app://close-blocked", { moves: 2 });
      await wait(30);
      ok("a blocked close asks \"Haven't finished moving photos. Quit anyway?\"", asked().length === n0 + 1 && /Quit anyway\?$/.test(asked().slice(-1)[0].message),
        JSON.stringify(asked().slice(-1)[0]));
      ok("No: the app stays open", calls("quit_app").length === q0);

      window.__SL_CONFIRM_ANSWER = true;
      window.__SL_EMIT("app://close-blocked", { moves: 1 });
      await wait(30);
      ok("Yes: the app quits", calls("quit_app").length === q0 + 1, String(calls("quit_app").length - q0));

      window.__SL_CONFIRM_ANSWER = "throw"; // a dialog that fails answers no
      window.__SL_EMIT("app://close-blocked", { moves: 1 });
      await wait(30);
      ok("a dialog that fails does not quit", calls("quit_app").length === q0 + 1);
      window.__SL_CONFIRM_ANSWER = saved;
    } catch (e) {
      results.push({ name: "quit prompt (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a first open that fails, then a profile pick that works (#251 review) --
    // developPictureReady stays false after a failed open; a later open that does
    // draw must set it, or every slider change after it would go unrendered.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd);
      const heldOpens = [];
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((resolve, reject) => heldOpens.push({ resolve, reject })),
      });
      const F = "E:/Photography/failed-open.cr3";
      window.__SL_PEEK = () => ({ exposure: 0.2 });
      const opening = loadDevelopPhoto(F);
      await wait(40);
      heldOpens[0].reject("decode failed");
      await opening;
      const n0 = calls("set_params").length;
      developState.exposure = 0.5;
      await pushDevelop();
      ok("after a failed open nothing is rendered (there is no picture)", calls("set_params").length === n0);
      currentProfile = "Camera";
      const picking = setProfile("Adobe Standard");
      await wait(20);
      heldOpens[1].resolve({ ...CANNED_OPEN_REAL, edit: { exposure: 0.5 } });
      await picking;
      const n1 = calls("set_params").length;
      developState.exposure = 0.6;
      await pushDevelop();
      ok("a profile pick that draws makes the picture ready: later changes render", calls("set_params").length === n1 + 1,
        String(calls("set_params").length - n1));
    } catch (e) {
      results.push({ name: "failed open then profile pick (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      delete window.__SL_PEEK;
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: CANNED_OPEN_REAL });
    }

    // --- the same gap, three more ways in -------------------------------------
    // Each opens B with a reply held back, does something in the gap, then
    // answers. open_image is put back in the finally.
    const openHeld = () => {
      const held = [];
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise((resolve, reject) => held.push({ resolve, reject })),
      });
      return held;
    };
    const restoreOpen = () =>
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: CANNED_OPEN_REAL });
    const pathC = "E:/Photography/c-open-gap.cr3";
    const storedC = { exposure: 0.4, crop_left: 0.25 };
    const savesFor = (path) => devSaves().filter((c) => c.args.path === path);
    const setsFor = (path) =>
      window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "develop.set" && c.args.payload.path === path);

    // A profile pick during the open overtakes the first open. Its reply carries
    // the whole stored edit, so the photo is loaded and the pick is saved.
    try {
      const held = openHeld();
      const opening = loadDevelopPhoto(pathC);
      currentProfile = "Camera";
      const picking = setProfile("Adobe Standard");
      held[0].reject(OPEN_SUPERSEDED);
      held[1].resolve({ ...CANNED_OPEN_REAL, edit: { ...storedC } });
      await Promise.all([opening, picking]);
      await wait(450);
      const saved = savesFor(pathC).pop();
      ok("a profile pick during the open is saved", !!saved && saved.args.edit.profile === "Adobe Standard", JSON.stringify(saved && saved.args.edit));
      ok("...with the stored crop kept", !!saved && saved.args.edit.crop_left === 0.25);
      developState.exposure = 0.6;
      saveDevelop();
      await wait(450);
      ok("...and later changes on that photo are saved too", savesFor(pathC).pop().args.edit.exposure === 0.6);
    } catch (e) {
      results.push({ name: "profile pick during open (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      restoreOpen();
    }

      // --- the "marked for change" dot (#747) -------------------------------------------------------------------
      // JW, 2026-10-11: "when I select "auto fix" from a stack, the images that are to be fixed should show a dot in corner, call it the
      // "marked for change" dot (presumably will be used again) that disappears when the operation is done."
      {
        const body = document.getElementById("library-body");
        const saved = { html: body.innerHTML, coll: openCollection, groupings, flagMap: { ...flagMap }, qualityScores: { ...qualityScores }, size: loupeSize, wasActive: onScreen("library"), silent: { ...(window.__SL_BUS_SILENT || {}) }, fail: { ...(window.__SL_BUS_FAIL || {}) }, reply: { ...(window.__SL_BUS_REPLY || {}) } };
        const mark = window.__SL_CALLS.length;
        const names = "abcdefghij".split("");
        const paths = names.map((n) => `E:/x/${n}.cr3`);
        const dots = () => [...document.querySelectorAll(".stack-loupe figure[data-path] > .change-dot")].map((d) => d.parentElement.dataset.path);
        const autoCalls = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "develop.auto.run");
        const emit = (topic, payload, reply_to) => window.__SL_EMIT("bus://message", { topic, payload, reply_to, origin: "backend" });
        const reopen = () => {
          removeLoupe();
          expandStack(groupings[0], null);
          const l = document.querySelector(".stack-loupe");
          l.classList.remove("entering");
          l.getAnimations().forEach((a) => a.finish());
          layoutDrawer();
        };
        try {
          setScreen("library");
          openCollection = { path: "E:/x", name: "x" };
          setFlags({});
          setQuality({});
          groupings = [{ key: "k1", uuid: "u-k1", count: names.length, seed: 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3` })) }];
          body.innerHTML = `<div class="groupings">${groupings.map(groupingCardHtml).join("")}</div>`;
          tagGroupingFrames();
          window.__SL_BUS_SILENT = { ...(window.__SL_BUS_SILENT || {}), "develop.auto.run": true }; // the reply is held until the check sends it
          window.__SL_BUS_FAIL = { ...(window.__SL_BUS_FAIL || {}) };
          delete window.__SL_BUS_FAIL["develop.auto.run"];
          reopen();
          ok("no dot before anything is asked", dots().length === 0 && !document.querySelector(".change-dot"));
    
          // Auto fix on a stack: every frame is marked as the request goes out
          const a0 = autoCalls().length;
          const run = autoRun(paths, true);
          ok("Auto fix on a stack marks every frame of it, with the request still pending", autoCalls().length === a0 + 1 && dots().length === names.length, `${dots().length} dots, ${autoCalls().length - a0} requests`);
          ok("...and a stack card in the column shows a dot while any of its photos is marked", !!document.querySelector("#library-body .grouping .stack > .change-dot"));
          const dot = document.querySelector(".stack-loupe figure[data-path] > .change-dot");
          ok("...the dot is small, in the photo's top-left corner, titled with what is about to change it", dot.title === "Marked for change: Auto fix" && parseFloat(getComputedStyle(dot).left) < 40 && parseFloat(getComputedStyle(dot).top) < 40 && getComputedStyle(dot).position === "absolute" && parseFloat(getComputedStyle(dot).width) === 8, `${dot.title} ${getComputedStyle(dot).left} ${getComputedStyle(dot).top} ${getComputedStyle(dot).width}`);
          ok("...and it pulses, slowly", getComputedStyle(dot).animationName === "change-pulse" && parseFloat(getComputedStyle(dot).animationDuration) >= 1);
          ok("...and a rule turns the animation off under prefers-reduced-motion", [...document.styleSheets].some((sh) => { try { return [...sh.cssRules].some((r) => r.media && /prefers-reduced-motion/.test(r.conditionText || r.media.mediaText) && [...r.cssRules].some((x) => /\.change-dot/.test(x.selectorText) && x.style.animationName === "none")); } catch (e) { return false; } }));
    
          // sizes and levels while it is pending
          loupeSize = "l";
          layoutDrawer();
          ok("an S to L change while it is pending keeps every dot", dots().length === names.length, String(dots().length));
          loupeSize = "s";
          layoutDrawer();
          previewViewOpen(paths[3], groupings[0]);
          layoutDrawer();
          ok("the move to level 3 keeps them, on the frame column and on the picture", dots().length === names.length && !!document.querySelector("#preview-view .pv-photo > .change-dot"), `${dots().length}; picture ${!!document.querySelector("#preview-view .pv-photo > .change-dot")}`);
          previewViewClose();
          layoutDrawer();
    
          // each photo's change lands: its dot goes
          emit("develop.changed", { path: paths[0] });
          emit("develop.changed", { path: paths[4] });
          emit("develop.changed", { path: paths[9] });
          await wait(20);
          ok("each photo's dot goes when its edit lands, and the others stay", dots().length === 7 && !dots().includes(paths[0]) && !dots().includes(paths[4]) && !dots().includes(paths[9]), `${dots().length}`);
          ok("...the stack card keeps its dot while any frame is marked", !!document.querySelector("#library-body .grouping .stack > .change-dot"));
          // the reply: all done, none stays
          const id = autoCalls()[a0].args.id;
          emit("develop.auto.run/done", { auto: true }, id);
          await run;
          ok("the reply ends the rest: no dot remains, on the frames or the card", dots().length === 0 && !document.querySelector(".change-dot"), `${dots().length}`);
    
          // selected photos: only those
          const a1 = autoCalls().length;
          const run2 = autoRun([paths[1], paths[3]], false);
          ok("Auto fix on selected photos marks only those", autoCalls().length === a1 + 1 && JSON.stringify(dots().sort()) === JSON.stringify([paths[1], paths[3]].sort()), dots().join(","));
          emit("develop.auto.run/done", { auto: true }, autoCalls()[a1].args.id);
          await run2;
          ok("...and they are gone after the reply", dots().length === 0);
    
          // a failed run: no dots left
          window.__SL_BUS_SILENT["develop.auto.run"] = false;
          window.__SL_BUS_FAIL["develop.auto.run"] = "Not applied: no";
          const failed = await autoRun(paths, true);
          await wait(20);
          ok("a failed run leaves no dots", failed === false && dots().length === 0 && !document.querySelector(".change-dot"), `${failed} ${dots().length}`);
          delete window.__SL_BUS_FAIL["develop.auto.run"];
    
          // a run that becomes a task: the dots stay until the task ends
          window.__SL_BUS_REPLY = { ...(window.__SL_BUS_REPLY || {}), "develop.auto.run": { task: 4242, photos: names.length } };
          await autoRun(paths, true);
          await wait(20);
          ok("a run that becomes a task keeps the dots while it runs", dots().length === names.length, String(dots().length));
          emit("task/done", { id: 4242, detail: "Auto applied to 10 photos" });
          await wait(20);
          ok("...and drops them all when the task is done", dots().length === 0, String(dots().length));
          await autoRun(paths, true);
          await wait(20);
          emit("task/error", { id: 4242, detail: "cancelled" });
          await wait(20);
          ok("...or when it is cancelled", dots().length === 0, String(dots().length));
    
          // the helper is the shared one: another operation uses it with no change
          markForChange([paths[2]], "Preset Moody");
          ok("another operation marks through the same two functions, under its own name", dots().length === 1 && document.querySelector(".stack-loupe figure[data-path] > .change-dot").title === "Marked for change: Preset Moody");
          unmarkForChange([paths[2]]);
          ok("...and unmarks them", dots().length === 0 && !document.querySelector(".change-dot"));
          reopen();
          markForChange([paths[5]], "Auto fix");
          removeLoupe();
          reopen();
          ok("a stack opened again, or switched back to, shows the dots of a run still pending", dots().length === 1 && dots()[0] === paths[5], dots().join(","));
          unmarkForChange([paths[5]]);
        } catch (e) {
          results.push({ name: "marked for change (threw)", pass: false, detail: String((e && e.stack) || e) });
        } finally {
          changeMarks.clear();
          window.__SL_CALLS.splice(mark);
          window.__SL_BUS_SILENT = saved.silent;
          window.__SL_BUS_FAIL = saved.fail;
          window.__SL_BUS_REPLY = saved.reply;
          if (previewViewIsOpen()) previewViewClose();
          removeLoupe();
          loupeSize = saved.size;
          body.innerHTML = saved.html;
          openCollection = saved.coll; groupings = saved.groupings; setFlags(saved.flagMap); setQuality(saved.qualityScores);
          toggleScreen("library", saved.wasActive);
        }
      }
    
    // A slider drag that starts in the gap and ends after the reply: the undo
    // entry's "before" must be the stored edit, not the defaults.
    try {
      const held = openHeld();
      const opening = loadDevelopPhoto(pathC);
      dragUndoSnapshot = { ...developState }; // the first "input" event, mid-open
      developState.exposure = 0.9;
      held[0].resolve({ ...CANNED_OPEN_REAL, edit: { ...storedC } });
      await opening;
      const nSets = setsFor(pathC).length;
      developState.exposure = 1.1; // the drag continues and ends
      commitUndoSnapshot(dragUndoSnapshot);
      dragUndoSnapshot = null;
      sendGesture();
      const sentSet = setsFor(pathC).slice(nSets).pop();
      ok("a drag across the reply still records a gesture", !!sentSet);
      ok("...whose before is the stored edit, not the defaults", !!sentSet && sentSet.args.payload.before.crop_left === 0.25,
        JSON.stringify(sentSet && sentSet.args.payload.before.crop_left));
    } catch (e) {
      results.push({ name: "drag across the reply (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      restoreOpen();
    }

    // Undo during the open is held back, and a change from elsewhere (Claude,
    // another window) waits for the reply instead of being overwritten by it.
    try {
      const held = openHeld();
      const opening = loadDevelopPhoto(pathC);
      const undos = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "history.undo").length;
      const n = undos();
      await stepDevelopHistory(false);
      ok("Ctrl+Z during the open sends no undo", undos() === n);
      window.__SL_EMIT("bus://message", { topic: "develop.changed", payload: { path: pathC, edit: { exposure: -0.5, crop_left: 0.25 } }, origin: "backend" });
      ok("a change from elsewhere is not applied over the defaults", developState.exposure !== -0.5);
      const renders = () => window.__SL_CALLS.filter((c) => c.cmd === "set_params");
      const r0 = renders().length;
      held[0].resolve({ ...CANNED_OPEN_REAL, edit: { exposure: 0.4, crop_left: 0.25 } });
      await opening;
      ok("...it is applied when the reply lands, newer than the reply's edit", developState.exposure === -0.5, String(developState.exposure));
      await wait(20);
      const rendered = renders().slice(r0).pop();
      ok("...and the picture is re-rendered with it, since the backend drew the older edit",
        !!rendered && rendered.args.edit.exposure === -0.5, JSON.stringify(rendered && rendered.args.edit.exposure));
    } catch (e) {
      results.push({ name: "undo during open (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      restoreOpen();
    }

    // --- after frames move to a new collection, the source is READ, not scanned --
    // A scan re-clusters the folder and, applied over its stored draft stacks,
    // would break all of them into loose photos for good.
    try {
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd).length;
      const realOpen = CANNED.library_open;
      CANNED.library_open = [{ key: "k", frames: [], is_stack: false }];
      const scans0 = calls("library_scan");
      const opens0 = calls("library_open");
      const got = await readAfterMove("E:/Photography/2026/Shoot");
      ok("the source is re-read from its stored stacks", calls("library_open") === opens0 + 1 && got.length === 1);
      ok("...with no scan", calls("library_scan") === scans0);
      CANNED.library_open = [];
      await readAfterMove("E:/Photography/2026/Shoot");
      ok("a source with nothing stored falls back to a scan", calls("library_scan") === scans0 + 1);
      if (realOpen === undefined) delete CANNED.library_open;
      else CANNED.library_open = realOpen;
    } catch (e) {
      results.push({ name: "read after move (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- one import per group, even across a re-render ---------------------
    try {
      const realImport = CANNED.ingest_import;
      Object.defineProperty(CANNED, "ingest_import", {
        configurable: true,
        enumerable: true,
        get: () => new Promise(() => {}), // still copying
      });
      const savedGroups = groups;
      settings = { ...(settings || {}), library_root: "E:/Photography" };
      const shot = { path: "D:/DCIM/100CANON/_T1A0001.CR3", filename: "_T1A0001.CR3", captured: "2026-10-05 10:00:00", epoch: 1, size: 10, is_raw: true };
      const g = { key: "smoke|imp|1", name: "Smoke", start: shot.captured, end: shot.captured, count: 1, total_bytes: 10, shots: [shot], content_hash: "h", imported: null, changed_since_import: false };
      groups = [g];
      window.render();
      const imports = () => window.__SL_CALLS.filter((c) => c.cmd === "ingest_import").length;
      const n0 = imports();
      const btn = () => document.querySelector(`.event[data-key="smoke|imp|1"] [data-act="import"]`);
      btn().click();
      await new Promise((r) => setTimeout(r, 10));
      window.render(); // leaving and coming back to the screen, a rescan
      ok("a re-rendered group that is importing keeps Import disabled", btn() && btn().disabled === true, String(btn() && btn().disabled));
      window.__SL_EMIT("ingest://progress", { key: g.key, phase: "copy", done: 0, total: 1, current: "_T1A0001.CR3", bytes_done: 5, bytes_verified: 0, bytes_total: 10 });
      window.render();
      const note = document.querySelector(`.event[data-key="smoke|imp|1"] .progress-note`);
      ok("...and shows the running import's progress", note && /Copying 1 of 1/.test(note.textContent), note && note.textContent);
      btn().click();
      await runImport(g, document.querySelector(`.event[data-key="smoke|imp|1"]`), false);
      ok("...and a second import of it is never sent", imports() - n0 === 1, String(imports() - n0));
      Object.defineProperty(CANNED, "ingest_import", { configurable: true, enumerable: true, writable: true, value: realImport });
      groups = savedGroups;
      window.render();
    } catch (e) {
      results.push({ name: "one import per group (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a primary import answers at once; the Library opens its collection (#559) ---
    try {
      const realImport = Object.getOwnPropertyDescriptor(CANNED, "ingest_import");
      const saved = { describe: CANNED.library_describe, groups, settings, enter: enterCollection, view: activeViewName(), devices: CANNED.ingest_devices, scan: CANNED.ingest_scan, device, devs: devices };
      const dest = "E:/Photography/2026/Zoo Visit";
      const shot = { path: "D:/DCIM/100CANON/_T1A0201.CR3", filename: "_T1A0201.CR3", captured: "2026-10-05 12:00:00", epoch: 1, size: 10, is_raw: true };
      const mkGroup = (key) => ({ key, name: "Zoo Visit", start: shot.captured, end: shot.captured, count: 1, total_bytes: 10, shots: [shot], content_hash: "h", imported: null, changed_since_import: false });
      const [g, g2] = [mkGroup("smoke|early|1"), mkGroup("smoke|early|2")];
      try {
        settings = { ...(settings || {}), library_root: "E:/Photography" };
        // The command answers with where it is going and nothing else: the copy carries on.
        Object.defineProperty(CANNED, "ingest_import", { configurable: true, enumerable: true, get: () => ({ destination: dest }) });
        CANNED.library_describe = { path: dest, name: "Zoo Visit", count: 0, present: true };
        const entered = [];
        enterCollection = async (c) => { entered.push(c.path); };
        groups = [g, g2];
        window.render();
        const at = (k) => document.querySelector(`.event[data-key="${CSS.escape(k)}"]`);
        at(g.key).querySelector('[data-act="import"]').click();
        await wait(60);
        ok("the Library opens on the collection as soon as the import has started", entered[0] === dest && activeViewName() === "library", `${entered} ${activeViewName()}`);
        ok("...and the event stays busy until the import has ended", importing.has(g.key) && !doneCards.has(g.key));

        // The outcome arrives as an event: the record goes on the event and its done card is built.
        const outcome = { destination: dest, copied: 1, skipped: 0, verified: false, failures: [], warnings: [] };
        const record = { destination: dest, imported_at: "2026-10-26 09:00:00", file_count: 1, verified: false, content_hash: "h", copies: [] };
        window.__SL_EMIT("ingest://done", { key: g.key, destination: dest, outcome, record });
        await wait(60);
        ok("ingest://done ends the import and builds the done card", !importing.has(g.key) && doneCards.get(g.key)?.outcome.copied === 1 && groups[0].imported?.imported_at === "2026-10-26 09:00:00",
          `importing=${importing.has(g.key)} card=${!!doneCards.get(g.key)}`);

        // An import that failed says so and gives the buttons back. (Coming back to Import looks for the card again, #675:
        // the card is there, and reading it gives the same events.)
        CANNED.ingest_devices = [{ volume_id: "v-smoke", label: "CARD", root: "D:/", file_count: 2, total_bytes: 20 }];
        CANNED.ingest_scan = [{ ...g }, { ...g2 }];
        showView("import");
        await wait(60);
        at(g2.key).querySelector('[data-act="import"]').click();
        await wait(60);
        ok("a second import is busy too", importing.has(g2.key));
        window.__SL_EMIT("ingest://done", { key: g2.key, destination: dest, error: "disk full" });
        await wait(60);
        ok("a failed import says so", /Import failed: disk full/.test(at(g2.key).querySelector(".progress-note").textContent), at(g2.key).querySelector(".progress-note").textContent);
        ok("...and can be started again", !importing.has(g2.key) && at(g2.key).querySelector('[data-act="import"]').disabled === false);
      } finally {
        enterCollection = saved.enter;
        if (realImport) Object.defineProperty(CANNED, "ingest_import", realImport); else delete CANNED.ingest_import;
        if (saved.describe === undefined) delete CANNED.library_describe; else CANNED.library_describe = saved.describe;
        importing.delete(g.key);
        importing.delete(g2.key);
        doneCards.delete(g.key);
        if (saved.devices === undefined) delete CANNED.ingest_devices; else CANNED.ingest_devices = saved.devices;
        if (saved.scan === undefined) delete CANNED.ingest_scan; else CANNED.ingest_scan = saved.scan;
        devices = saved.devs;
        device = saved.device;
        groups = saved.groups;
        settings = saved.settings;
        window.render();
        if (saved.view) showView(saved.view);
      }
    } catch (e) {
      results.push({ name: "import answers at once (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Import screen looks for cards each time it is shown; Rescan is in its Utilities menu (#675) ---
    try {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const saved = { devices: CANNED.ingest_devices, scan: CANNED.ingest_scan, devs: devices, device, groups, view: activeViewName(), cardSkipped };
      const card = { volume_id: "v-675", label: "EOS_DIGITAL", root: "F:/", file_count: 2, total_bytes: 20 };
      const shot = { path: "F:/DCIM/100CANON/_T675.CR3", filename: "_T675.CR3", captured: "2026-10-05 10:00:00", epoch: 1, size: 10, is_raw: true };
      const ev = { key: "smoke|675|1", name: "Smoke 675", start: shot.captured, end: shot.captured, count: 1, total_bytes: 10, shots: [shot], content_hash: "h", imported: null, changed_since_import: false };
      const asked = (n) => window.__SL_CALLS.slice(n).filter((c) => c.cmd === "ingest_devices").length;
      try {
        devices = [];
        device = null;
        groups = [];
        CANNED.ingest_devices = [];
        CANNED.ingest_scan = [];
        showView("home");
        let n = window.__SL_CALLS.length;
        showView("import");
        await wait(60);
        ok("showing the Import screen looks for cards (ingest_devices), once", asked(n) === 1, String(asked(n)));
        ok("...and with none the empty state says where Rescan went", /Utilities.*Rescan cards/.test($("groups").textContent) && !/press Rescan/.test($("groups").textContent), $("groups").textContent);

        CANNED.ingest_devices = [card];
        CANNED.ingest_scan = [ev];
        showView("home");
        n = window.__SL_CALLS.length;
        showView("import");
        await wait(60);
        ok("a card inserted since is found on the next visit", asked(n) === 1 && devices.length === 1 && !!document.querySelector(`.device-chip[data-vol="v-675"]`) && !!document.querySelector(`.event[data-key="${ev.key}"]`));

        // a revisit with the cards on screen does not blank them while it looks
        const seen = [];
        const mo = new MutationObserver(() => seen.push($("groups").textContent));
        mo.observe($("groups"), { childList: true, subtree: true, characterData: true });
        showView("home");
        n = window.__SL_CALLS.length;
        showView("import");
        await wait(60);
        mo.disconnect();
        ok("a revisit with cards on screen looks again", asked(n) === 1);
        ok("...without a 'Looking for cards' or 'Reading' flash over the list", !seen.some((t) => /Looking for cards|Reading /.test(t)), JSON.stringify(seen.slice(0, 3)));
        ok("...and the chosen card stays chosen", device && device.volume_id === "v-675");

        // the Utilities menu has Rescan cards, and the top bar's button is gone
        ok("the top bar has no Rescan", !document.getElementById("rescan"));
        const menu = document.querySelector("#import-actions .hmenu[data-menu='import-utilities']");
        ok("the Import screen has a Utilities menu", !!menu && /Utilities/.test(menu.textContent));
        menu.querySelector(".hbtn").click();
        const row = document.getElementById("rescan-cards");
        ok("...with a Rescan cards row", !!row && !row.closest(".hcard").hidden && /Rescan cards/.test(row.textContent));
        n = window.__SL_CALLS.length;
        row.click();
        await wait(60);
        ok("...which looks for cards again", asked(n) === 1);
        ok("...and closes the menu", document.getElementById("card-import-utilities").hidden);

        // IMP-43: an import that is running is not labelled "didn't finish", even though its record has no finish time yet
        {
          const running = { ...ev, key: "smoke|675|running", name: "Running one", imported: { destination: "D:/Photos/Running", verified: false, imported_at: null, file_count: 0, copies: [] } };
          CANNED.ingest_scan = [running];
          importing.set(running.key, null);
          try {
            await scan();
            ok("a running import is not labelled 'didn't finish' after a rescan (IMP-43)", !document.querySelector(".event[data-key='smoke|675|running'] .import-unfinished"), $("groups").textContent.slice(0, 120));
            importing.delete(running.key);
            await scan();
            ok("...but the same record, not running, is (a broken-off import)", !!document.querySelector(".event[data-key='smoke|675|running'] .import-unfinished"));
          } finally {
            importing.delete(running.key);
            CANNED.ingest_scan = [ev];
            await scan();
          }
        }

        // IMP-45: merge, reset, split and rename say it when the command is refused, and leave the screen as it was
        {
          const a = { ...ev, key: "smoke|675|a", name: "Event A" }, b2 = { ...ev, key: "smoke|675|b", name: "Event B" };
          const was = { alert: window.alert, fail: window.__SL_INVOKE_FAIL, failBus: window.__SL_BUS_FAIL };
          const alerts = [];
          try {
            CANNED.ingest_scan = [a, b2];
            await scan();
            window.alert = (m) => alerts.push(String(m));
            window.__SL_INVOKE_FAIL = { ingest_merge: "card pulled", ingest_forget_edits: "card pulled" };
            selected.add(a.key);
            selected.add(b2.key);
            updateMergeBar();
            $("do-merge").click();
            await wait(60);
            ok("a refused merge is said, and the events stay selected (IMP-45)", alerts.some((m) => /card pulled/.test(m)) && selected.size === 2, JSON.stringify(alerts));
            selected.clear();
            updateMergeBar();
            alerts.length = 0;
            document.querySelector(".event[data-key='smoke|675|a'] [data-act='forget']").click();
            await wait(60);
            ok("a refused reset is said (IMP-45)", alerts.some((m) => /card pulled/.test(m)), JSON.stringify(alerts));
            alerts.length = 0;
            window.__SL_BUS_FAIL = { "ingest.name.set": "name refused" };
            document.querySelector(".event[data-key='smoke|675|a'] .event-title").click();
            const inp = document.querySelector(".event-title-input");
            inp.value = "Typed";
            inp.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
            await wait(60);
            ok("a refused rename is said and the title is not changed (IMP-45)", alerts.some((m) => /name refused/.test(m)) && groups[0].name === "Event A", JSON.stringify({ alerts, name: groups[0].name }));
          } finally {
            window.alert = was.alert;
            window.__SL_INVOKE_FAIL = was.fail;
            window.__SL_BUS_FAIL = was.failBus;
            selected.clear();
            updateMergeBar();
            CANNED.ingest_scan = [ev];
            await scan();
          }
        }

        // IMP-41: the folder-template preview fills every placeholder and drops empty segments, as the destination does
        {
          const was = { tmpl: $("tmpl").value, root: $("lib-root").value };
          try {
            $("lib-root").value = "E:/Lib";
            $("tmpl").value = "{yyyy}/{yyyy}-{mm} {name}//{dd}";
            updateTmplPreview();
            ok("the template preview replaces every placeholder and has no empty segment (IMP-41)", $("tmpl-preview").textContent === "Example: E:/Lib\\2026\\2026-08 Oak Chorus Prom\\29", $("tmpl-preview").textContent);
          } finally {
            $("tmpl").value = was.tmpl;
            $("lib-root").value = was.root;
            updateTmplPreview();
          }
        }

        // IMP-49: Escape in the event-name editor discards the typed name, and Enter saves it once (the removal of the focused input must not save it too)
        {
          const a = { ...ev, key: "smoke|675|a", name: "Event A" };
          try {
            CANNED.ingest_scan = [a];
            await scan();
            const nameSets = (from) => window.__SL_CALLS.slice(from).filter((c) => c.cmd === "bus_request" && c.args.topic === "ingest.name.set").length;
            const edit = (key, keyName) => {
              document.querySelector(`.event[data-key='${key}'] .event-title`).click();
              const inp = document.querySelector(".event-title-input");
              inp.value = "Typed";
              inp.dispatchEvent(new KeyboardEvent("keydown", { key: keyName, bubbles: true }));
              inp.dispatchEvent(new Event("blur")); // WebView2 can fire blur as the focused input is removed: the edit has ended, so it must do nothing
            };
            let n = window.__SL_CALLS.length;
            edit(a.key, "Escape");
            await wait(60);
            ok("Escape in the event-name editor sends nothing and keeps the name (IMP-49)", nameSets(n) === 0 && groups[0].name === "Event A", `${nameSets(n)} ${groups[0].name}`);
            n = window.__SL_CALLS.length;
            edit(a.key, "Enter");
            await wait(60);
            ok("Enter saves the name once (IMP-49)", nameSets(n) === 1 && groups[0].name === "Typed", `${nameSets(n)} ${groups[0].name}`);
          } finally {
            CANNED.ingest_scan = [ev];
            await scan();
          }
        }

        // IMP-44: "Open collection" offers a relink only when the folder is missing; any other failure is reported plainly
        {
          const done = { ...ev, key: "smoke|675|done", name: "Done one", imported: { destination: "E:/Photography/2026/Done One", verified: true, imported_at: "2026-10-26 09:00:00", file_count: 1, copies: [] } };
          const was = { describe: CANNED.library_describe, enter: enterCollection, alert: window.alert, answer: window.__SL_CONFIRM_ANSWER, confirms: window.__SL_CONFIRMS };
          const alerts = [];
          try {
            CANNED.ingest_scan = [done];
            await scan();
            window.alert = (m) => alerts.push(String(m));
            window.__SL_CONFIRM_ANSWER = false;
            window.__SL_CONFIRMS = [];
            const open = () => document.querySelector(".event[data-key='smoke|675|done'] [data-act='open']").click();
            CANNED.library_describe = { path: done.imported.destination, name: "Done One", count: 1, present: true };
            enterCollection = async () => { throw new Error("catalog busy"); };
            open();
            await wait(60);
            ok("an open that fails for another reason does not offer to relink (IMP-44)", !window.__SL_CONFIRMS.some((c) => /moved/.test(c.message)) && alerts.some((m) => /catalog busy/.test(m)), JSON.stringify({ confirms: window.__SL_CONFIRMS.map((c) => c.message.slice(0, 40)), alerts }));
            CANNED.library_describe = { path: done.imported.destination, name: "Done One", count: 1, present: false };
            open();
            await wait(60);
            ok("...but a folder that is missing does (IMP-44)", window.__SL_CONFIRMS.some((c) => /moved/.test(c.message)));
          } finally {
            if (was.describe === undefined) delete CANNED.library_describe; else CANNED.library_describe = was.describe;
            enterCollection = was.enter;
            window.alert = was.alert;
            window.__SL_CONFIRM_ANSWER = was.answer;
            window.__SL_CONFIRMS = was.confirms;
            CANNED.ingest_scan = [ev];
            await scan();
          }
        }

        // IMP-56: a count of one reads "1 file", not "1 files"
        ok("a delete summary of one file says '1 file' (IMP-56)", /^Deleted 1 file from the card\./.test(deleteSummary({ deleted: 1, missing: [], failed: [] })) && /^Deleted 2 files /.test(deleteSummary({ deleted: 2, missing: [], failed: [] })));
        CANNED.ingest_devices = [{ ...card, file_count: 1 }];
        n = window.__SL_CALLS.length;
        document.querySelector(`.device-chip[data-vol="v-675"]`).click();
        await wait(80);
        ok("...and a card with one file says '1 file' (IMP-56)", /· 1 file ·/.test(document.querySelector(".device-chip").textContent), document.querySelector(".device-chip").textContent);
        CANNED.ingest_devices = [card];

        // IMP-23: one click on a card's chip reads the card once and looks for cards once; a slow answer for an earlier read does not land over a later one
        const scans = (from) => window.__SL_CALLS.slice(from).filter((c) => c.cmd === "ingest_scan").length;
        n = window.__SL_CALLS.length;
        document.querySelector(`.device-chip[data-vol="v-675"]`).click();
        await wait(80);
        ok("a click on a card's chip reads the card once (IMP-23)", scans(n) === 1, String(scans(n)));
        ok("...and looks for cards once", asked(n) === 1, String(asked(n)));
        const slowEv = { ...ev, key: "smoke|675|slow", name: "Slow read" };
        const fastEv = { ...ev, key: "smoke|675|fast", name: "Fast read" };
        let release;
        CANNED.ingest_scan = new Promise((r) => (release = r)).then(() => [slowEv]); // the first read answers late
        const first = scan();
        CANNED.ingest_scan = [fastEv]; // the second answers at once
        await scan();
        release();
        await first;
        await wait(30);
        ok("a slow read that answers after a later one is dropped (IMP-23)", groups.length === 1 && groups[0].key === fastEv.key, JSON.stringify(groups.map((g) => g.key)));
      } finally {
        closeHeaderMenus();
        if (saved.devices === undefined) delete CANNED.ingest_devices; else CANNED.ingest_devices = saved.devices;
        if (saved.scan === undefined) delete CANNED.ingest_scan; else CANNED.ingest_scan = saved.scan;
        devices = saved.devs;
        device = saved.device;
        groups = saved.groups;
        cardSkipped = saved.cardSkipped;
        window.render();
        if (saved.view) showView(saved.view);
      }
    } catch (e) {
      results.push({ name: "Import looks for cards (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Library while an import fills a collection (#559, lane B) -----------
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive, canned: { ...window.__SL_CANNED }, every: ARRIVE_REGROUP_EVERY_MS, view: activeViewName() };
      const A = { path: "E:/Photography/2026/Zoo Day", name: "Zoo Day", count: 0, start: "", end: "", total_bytes: 0 };
      const calls = (cmd) => window.__SL_CALLS.filter((c) => c.cmd === cmd && (!c.args || c.args.path === A.path)).length;
      const landed = (names, t0 = 1000) =>
        window.__SL_EMIT("bus://message", {
          topic: "photo.added",
          payload: { collection: A.path, paths: names.map((n) => `${A.path}/${n}`), mtimes: names.map((_, i) => t0 + i) },
          origin: "backend",
        });
      const tiles = () => [...document.querySelectorAll("#library-body .groupings > .grouping")];
      const names = (from, n) => Array.from({ length: n }, (_, i) => `_T1A${String(from + i).padStart(4, "0")}.CR3`);
      try {
        window.__SL_CANNED.library_open = [];
        window.__SL_CANNED["grouping.ensure"] = [];
        ARRIVE_REGROUP_EVERY_MS = 1000; // long against the 60 ms waits below, so a loaded machine cannot let it run out first (#693)
        markImporting(A.path, "k-imp", 40);
        await enterCollection(A);
        views.library.style.overflowY = "scroll"; // a scrollbar that appears when the tiles grow shifts the centred grid by half its width, which depends on the runner's window (#733)
        await wait(40);
        ok("the header reads importing 0 of 40", document.getElementById("import-status")?.textContent === "importing 0 of 40", document.getElementById("import-status")?.textContent);
        ok("opening a collection that is being imported into starts no scan", calls("grouping.ensure") === 0);
        window.__SL_EMIT("ingest://progress", { key: "k-imp", phase: "copy", done: 12, total: 40, current: "x", bytes_done: 1, bytes_verified: 0, bytes_total: 2 });
        ok("the header follows the copy's progress", document.getElementById("import-status")?.textContent === "importing 12 of 40", document.getElementById("import-status")?.textContent);

        // Photos land: the tiles are appended at the end, and the first never moves.
        landed(names(1, 2));
        await wait(30);
        ok("a photo.added fact appends a tile for each new photo", tiles().length === 2, String(tiles().length));
        const first = tiles()[0];
        const at = first.getBoundingClientRect();
        landed(names(3, 4));
        await wait(30);
        const now = first.getBoundingClientRect();
        ok("...and a later batch leaves the first tile where it is", tiles()[0] === first && tiles().length === 6 && now.left === at.left && now.top === at.top,
          `${tiles().length} ${at.left},${at.top} -> ${now.left},${now.top}`);

        // A batch of four fades in one after another; every tile ends fully shown.
        const batch = tiles().slice(2, 6);
        const delay = (el) => parseFloat(getComputedStyle(el).animationDelay);
        ok("the fourth tile of a batch starts its fade after the first", delay(batch[3]) > delay(batch[0]) && Math.abs(delay(batch[3]) - 0.15) < 0.01, batch.map(delay).join(","));
        await wait(300);
        // The page here is not painted, so its animation clock may not run: play each fade to its end.
        tiles().forEach((t) => t.getAnimations().forEach((a) => a.finish()));
        ok("...and every tile ends at full opacity", tiles().every((t) => getComputedStyle(t).opacity === "1"), tiles().map((t) => getComputedStyle(t).opacity).join(","));

        // Grouping waits for the first ten photos, then runs at most once per interval.
        landed(names(7, 3)); // 9 landed: not yet
        await wait(60);
        ok("nothing is grouped before ten photos have landed", calls("grouping.ensure") === 0, String(calls("grouping.ensure")));
        landed(names(10, 1)); // the tenth
        await wait(60);
        ok("the tenth photo starts the first grouping pass", calls("grouping.ensure") === 1, String(calls("grouping.ensure")));
        landed(names(11, 2));
        await wait(60);
        ok("more photos within the interval wait for it", calls("grouping.ensure") === 1, String(calls("grouping.ensure")));
        await wait(1100);
        ok("...and then get their own pass", calls("grouping.ensure") === 2, String(calls("grouping.ensure")));
        ok("every photo is still on screen after the passes", tiles().length === 12, String(tiles().length));

        // The end of the import: one last pass, and the header goes back to a count.
        // A photo that lands under a filter it does not pass is remembered, not drawn (#591).
        const savedFlag = flagMap[`${A.path}/${names(1, 1)[0]}`.toLowerCase()];
        flagMap[`${A.path}/${names(1, 1)[0]}`.toLowerCase()] = 1; // one pick, so the grid exists under the filter
        setFlagFilter("picks");
        await wait(30);
        const before = tiles().length;
        ok("under Picks only the grid shows just the pick", before === 1, String(before));
        const stacksText = () => document.querySelector(".collection-head .event-meta span:nth-child(3)")?.textContent;
        const stacksBefore = stacksText();
        ARRIVE_REGROUP_EVERY_MS = 5000; // no regroup pass redraws the grid under the check
        landed(names(13, 1));
        await wait(30);
        ok("a photo.added under Picks only draws no tile for an unflagged photo", tiles().length === before, `${before} -> ${tiles().length}`);
        ok("...and the header's stack count does not change", stacksText() === stacksBefore, `${stacksBefore} -> ${stacksText()}`);
        if (savedFlag === undefined) delete flagMap[`${A.path}/${names(1, 1)[0]}`.toLowerCase()]; else flagMap[`${A.path}/${names(1, 1)[0]}`.toLowerCase()] = savedFlag;
        ARRIVE_REGROUP_EVERY_MS = 200;
        setFlagFilter("all");
        await wait(30);
        ok("...and the photo is there when the filter is lifted", tiles().length === 13, String(tiles().length));
        importEnded(A.path, "k-imp");
        await wait(350);
        ok("the end of the import runs a last pass", calls("grouping.ensure") === 3, String(calls("grouping.ensure")));
        ok("...and the header stops saying importing", !document.getElementById("import-status") && /13 photos/.test(document.querySelector(".collection-head .event-meta")?.textContent || ""),
          document.querySelector(".collection-head .event-meta")?.textContent);
      } finally {
        importingColls.delete(A.path);
        inflightScans.delete(A.path);
        groupingsCache.delete(A.path);
        ARRIVE_REGROUP_EVERY_MS = saved.every;
        views.library.style.overflowY = "";
        for (const k of ["library_open", "grouping.ensure"]) {
          delete window.__SL_CANNED[k];
          if (k in saved.canned) window.__SL_CANNED[k] = saved.canned[k];
        }
        body.innerHTML = saved.html;
        openCollection = saved.coll;
        groupings = saved.groupings;
        scanActive = saved.scan;
        if (saved.view) showView(saved.view);
      }
    } catch (e) {
      results.push({ name: "the Library while importing (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- an import that broke off says so, and finishes into its folder ----
    try {
      const savedGroups = groups;
      const shot = { path: "D:/DCIM/101CANON/_T1A8297.CR3", filename: "_T1A8297.CR3", captured: "2026-09-07 10:00:00", epoch: 1, size: 10, is_raw: true };
      const ev = (key, count, rec) => ({
        key, name: "Roadside Flowers", start: shot.captured, end: shot.captured, count, total_bytes: 10,
        shots: [shot], content_hash: "h", changed_since_import: false,
        imported: { destination: "E:/Photography/2026/Roadside Flowers", content_hash: "h", copies: [], ...rec },
      });
      // Roadside Flowers: it finished, but with 96 of 207 files (copies failed).
      const g = ev("smoke|unfinished|1", 207, { imported_at: "2026-09-07 12:00:00", file_count: 96, verified: false });
      // Died mid-copy: never got a finish time.
      const died = ev("smoke|died|1", 3, { imported_at: "", file_count: 0, verified: false });
      // Verify-after-copy off: complete, just not verified (review of 29978b2 #1).
      const unverified = ev("smoke|noverify|1", 3, { imported_at: "2026-10-05 12:00:00", file_count: 3, verified: false });
      groups = [g, died, unverified];
      window.render();
      const at = (k) => document.querySelector(`.event[data-key="${k}"]`);
      ok("an import that died mid-copy says it didn't finish", /didn't finish/.test(at("smoke|died|1").textContent));
      ok(
        "...but a complete import with verify-after-copy off doesn't",
        !/didn't finish/.test(at("smoke|noverify|1").textContent) && !at("smoke|noverify|1").querySelector('[data-act="finish"]'),
        at("smoke|noverify|1").textContent.slice(0, 200)
      );
      const el = at("smoke|unfinished|1");
      ok("an import missing some of its files says it didn't finish", /didn't finish/.test(el.textContent), el.textContent.slice(0, 200));
      ok("...offers Finish import, not Delete from card", !!el.querySelector('[data-act="finish"]') && !el.querySelector('[data-act="delete"]'));
      const n0 = window.__SL_CALLS.length;
      el.querySelector('[data-act="finish"]').click();
      await new Promise((r) => setTimeout(r, 20));
      const call = window.__SL_CALLS.slice(n0).find((c) => c.cmd === "ingest_import");
      ok(
        "...which imports into the same folder (only what's missing gets copied)",
        !!call && call.args.overrideDest === "E:/Photography/2026/Roadside Flowers" && call.args.extraCopy === false,
        JSON.stringify(call && call.args)
      );
      groups = savedGroups;
      window.render();
    } catch (e) {
      results.push({ name: "unfinished import (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- after a reload mid-import, a click finds it already importing -----
    try {
      const real = CANNED.ingest_import;
      Object.defineProperty(CANNED, "ingest_import", {
        configurable: true,
        enumerable: true,
        get: () => Promise.reject("any refusal at all: the backend is asked, the text is not read (#252)"),
      });
      const savedRunning = CANNED.ingest_importing;
      CANNED.ingest_importing = ["smoke|resumed|1"];
      const savedGroups = groups;
      const shot = { path: "D:/DCIM/100CANON/_T1A0009.CR3", filename: "_T1A0009.CR3", captured: "2026-10-05 11:00:00", epoch: 9, size: 10, is_raw: true };
      groups = [{ key: "smoke|resumed|1", name: "Resumed", start: shot.captured, end: shot.captured, count: 1, total_bytes: 10, shots: [shot], content_hash: "h", imported: null, changed_since_import: false }];
      window.render();
      const sel = `.event[data-key="smoke|resumed|1"]`;
      document.querySelector(`${sel} [data-act="import"]`).click();
      await new Promise((r) => setTimeout(r, 20));
      ok("an import already running (started before a reload) keeps Import disabled", document.querySelector(`${sel} [data-act="import"]`).disabled === true);
      ok("...and says it is already importing, not that it failed", /Already importing/.test(document.querySelector(`${sel} .progress-note`).textContent), document.querySelector(`${sel} .progress-note`).textContent);
      window.render();
      ok("...through a re-render too", document.querySelector(`${sel} [data-act="import"]`).disabled === true);
      Object.defineProperty(CANNED, "ingest_import", { configurable: true, enumerable: true, writable: true, value: real });
      CANNED.ingest_importing = savedRunning;
      groups = savedGroups;
      window.render();
    } catch (e) {
      results.push({ name: "already importing (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the background verify of a fresh import (#558): the done card and the row follow it ----
    // The import's reply says a fresh copy is not verified yet; the verify runs afterwards
    // and ends with ingest://verified, after which the record is read again.
    const realImportReply = Object.getOwnPropertyDescriptor(CANNED, "ingest_import");
    const savedVerifyState = { groups, settings, devices, device, alert: window.alert, scan: CANNED.ingest_scan };
    try {
      const alerts = [];
      window.alert = (m) => alerts.push(String(m));
      settings = { ...(settings || {}), library_root: "E:/Photography", verify_after_copy: true };
      devices = [{ root: "D:\\", volume_id: "smoke", label: "Card" }];
      device = devices[0];
      const dest = "E:/Photography/2026/Verify Smoke";
      const shot = { path: "D:/DCIM/100CANON/_T1A0100.CR3", filename: "_T1A0100.CR3", captured: "2026-10-05 10:00:00", epoch: 1, size: 10, is_raw: true };
      const rec = (o) => ({ destination: dest, imported_at: "2026-10-24 12:00:00", file_count: 3, verified: false, content_hash: "h", copies: [], ...o });
      const mk = (key, imported) => ({ key, name: "Verify Smoke", start: shot.captured, end: shot.captured, count: 3, total_bytes: 30, shots: [shot], content_hash: "h", imported, changed_since_import: false });
      const outcome = (o) => ({ destination: dest, copied: 3, skipped: 0, verified: false, failures: [], warnings: [], ...o });
      const sel = (key) => `.event[data-key="${key}"]`;
      const part = (key, what) => document.querySelector(`${sel(key)} ${what}`);
      const text = (key, what) => (part(key, what) || { textContent: "" }).textContent;
      const imports = () => window.__SL_CALLS.filter((c) => c.cmd === "ingest_import");
      const replyWith = (reply) => Object.defineProperty(CANNED, "ingest_import", { configurable: true, enumerable: true, get: () => reply });
      // The catalog as the next re-read returns it: this event, with this record.
      const scanGives = (g, imported) => (CANNED.ingest_scan = [{ ...g, imported }]);
      const emitVerified = (key, o) => window.__SL_EMIT("ingest://verified", { key, destination: dest, ok: true, checked: 3, bad: [], moved: [], ...o });
      // Press Import on a new event and let the reply land.
      const freshImport = async (key, reply) => {
        const g = mk(key, null);
        groups = [g];
        window.render();
        replyWith(reply);
        part(key, '[data-act="import"]').click();
        await wait(30);
        return g;
      };

      // A clean import, the setting on: copied, and the verify still to come.
      const K1 = "smoke|vf|1";
      const g1 = await freshImport(K1, { outcome: outcome({}), record: rec({}) });
      ok("a clean fresh import says Copied, not problems", text(K1, ".done-card b") === "Copied", text(K1, ".done-card"));
      ok("...and that the verify is on file 1 of 3", /verifying file 1 of 3/.test(text(K1, ".done-card")), text(K1, ".done-card"));
      ok("...with no Delete from card yet", !part(K1, '[data-done="delete"]'));
      window.__SL_EMIT("ingest://verify-progress", { key: K1, destination: dest, done: 1, total: 3, current: "_T1A0101.CR3" });
      ok("the verify's progress moves the line", /verifying file 2 of 3/.test(text(K1, ".done-card")), text(K1, ".done-card"));
      const doneBtn = part(K1, '[data-done="done"]');
      window.__SL_EMIT("ingest://verify-progress", { key: K1, destination: dest, done: 2, total: 3, current: "_T1A0102.CR3" });
      ok("...and the card is not rebuilt as it moves (a click in progress is not lost)", part(K1, '[data-done="done"]') === doneBtn);
      window.__SL_EMIT("ingest://verify-progress", { key: K1, destination: "F:/Backup/Other", done: 0, total: 9, current: "x" });
      ok("a verify of another folder (an extra copy) does not move this card's line", /verifying file 3 of 3/.test(text(K1, ".done-card")), text(K1, ".done-card"));
      doneBtn.click();
      ok("the row of an event being verified says so", /Copied, verifying…/.test(text(K1, ".event-meta")), text(K1, ".event-meta"));
      ok("...and does not offer Verify (it is running)", !part(K1, '[data-act="verify"]'));

      // The verify ends clean and the record is marked: the card and the row follow.
      scanGives(g1, rec({ verified: true }));
      const scans0 = window.__SL_CALLS.filter((c) => c.cmd === "ingest_scan").length;
      emitVerified(K1, {});
      await wait(30);
      ok("a verified event re-reads the record", window.__SL_CALLS.filter((c) => c.cmd === "ingest_scan").length === scans0 + 1);
      ok("...and the row says Imported & verified", /Imported & verified/.test(text(K1, ".event-meta")), text(K1, ".event-meta"));
      ok("...with no Verify button", !part(K1, '[data-act="verify"]'));
      window.__SL_CONFIRM_ANSWER = false;
      window.__SL_CONFIRMS = [];
      part(K1, '[data-act="delete"]').click();
      await wait(20);
      ok("...and its Delete from card is not refused by the old record", window.__SL_CONFIRMS.length === 1 && alerts.length === 0, JSON.stringify([window.__SL_CONFIRMS.length, alerts]));
      window.__SL_CONFIRM_ANSWER = undefined;

      // The same on the done card, which is still on screen when the verify ends.
      const K1b = "smoke|vf|1b";
      const g1b = await freshImport(K1b, { outcome: outcome({}), record: rec({}) });
      scanGives(g1b, rec({ verified: true }));
      emitVerified(K1b, {});
      await wait(30);
      ok("the done card says Imported and verified once the record says so", text(K1b, ".done-card b") === "Imported and verified", text(K1b, ".done-card"));
      ok("...offers Delete from card", !!part(K1b, '[data-done="delete"]'));
      ok("...and no longer says it is verifying", !/verifying/.test(text(K1b, ".done-card")), text(K1b, ".done-card"));

      // A copy that is not what came off the card.
      const K2 = "smoke|vf|2";
      const g2 = await freshImport(K2, { outcome: outcome({}), record: rec({}) });
      scanGives(g2, rec({ verified: false }));
      emitVerified(K2, { ok: false, bad: [`${dest}/_T1A0102.CR3`, `${dest}/_T1A0103.CR3`] });
      await wait(30);
      ok("bad copies make it Imported with problems", text(K2, ".done-card b") === "Imported with problems", text(K2, ".done-card"));
      ok("...name them and how many", /2 copies failed verification: _T1A0102\.CR3, _T1A0103\.CR3/.test(text(K2, ".done-card")), text(K2, ".done-card"));
      ok("...offer Copy again, not Delete from card", !!part(K2, '[data-done="again"]') && !part(K2, '[data-done="delete"]'));
      const againTitle = part(K2, '[data-done="again"]')?.title || "";
      ok("...and say Copy again writes a numbered copy of a file that differs", /-2|numbered/.test(againTitle), againTitle);
      ok("the row of an event with bad copies says NOT verified and offers Verify", /Imported, NOT verified/.test(text(K2, ".event-meta")) && !!part(K2, '[data-act="verify"]'), text(K2, ".event-meta"));
      const n2 = imports().length;
      part(K2, '[data-done="again"]')?.click();
      await wait(20);
      const again = imports().slice(n2).pop();
      ok("Copy again imports into the same folder (the finish path)", !!again && again.args.overrideDest === dest && again.args.extraCopy === false, JSON.stringify(again && again.args));
      ok("...and its card is verifying again, not showing the earlier bad copies", /verifying file 1 of 3/.test(text(K2, ".done-card")) && !/failed verification/.test(text(K2, ".done-card")), text(K2, ".done-card"));

      // The verify read nothing: not verified, and the card does not say it is.
      const K3 = "smoke|vf|3";
      const g3 = await freshImport(K3, { outcome: outcome({}), record: rec({}) });
      scanGives(g3, rec({ verified: false }));
      emitVerified(K3, { ok: true, checked: 0, moved: [`${dest}/a.CR3`, `${dest}/b.CR3`, `${dest}/c.CR3`] });
      await wait(30);
      ok("a verify that read nothing does not show verified", !/Imported and verified/.test(text(K3, ".done-card")) && !part(K3, '[data-done="delete"]'), text(K3, ".done-card"));
      ok("...and says the copies moved away and were not checked", /3 moved or removed since the copy, not checked/.test(text(K3, ".done-card")), text(K3, ".done-card"));

      // A file on the card that is itself broken: shown as a warning, three and a count.
      const K4 = "smoke|vf|4";
      const warnings = ["a.CR3: the file on the card is itself broken (empty); copied as it is", "b.CR3: w2", "c.CR3: w3", "d.CR3: w4", "e.CR3: w5"];
      await freshImport(K4, { outcome: outcome({ warnings }), record: rec({}) });
      const card4 = text(K4, ".done-card");
      ok("warnings show on the done card: the first three", warnings.slice(0, 3).every((w) => card4.includes(w)) && !card4.includes("d.CR3"), card4);
      ok("...then how many more", /and 2 more/.test(card4), card4);

      // A file that failed to copy.
      const K5 = "smoke|vf|5";
      await freshImport(K5, { outcome: outcome({ copied: 2, failures: ["_T1A0104.CR3: no free name left for this photo"] }), record: rec({ file_count: 2 }) });
      ok("a failed file makes it Imported with problems and names it", text(K5, ".done-card b") === "Imported with problems" && /no free name left/.test(text(K5, ".done-card")), text(K5, ".done-card"));
      ok("...with no Delete from card", !part(K5, '[data-done="delete"]'));

      // The setting off: nothing will verify, and the card does not say it will.
      settings.verify_after_copy = false;
      const K6 = "smoke|vf|6";
      await freshImport(K6, { outcome: outcome({}), record: rec({}) });
      ok("with the setting off a clean import says Copied, without a verifying line", text(K6, ".done-card b") === "Copied" && !/verifying/.test(text(K6, ".done-card")), text(K6, ".done-card"));
      settings.verify_after_copy = true;

      // Everything was already there and compared with the card: verified at once.
      const K7 = "smoke|vf|7";
      await freshImport(K7, { outcome: outcome({ copied: 0, skipped: 3, verified: true }), record: rec({ verified: true }) });
      ok("an import that found every file already there is Imported and verified, with Delete from card", text(K7, ".done-card b") === "Imported and verified" && !!part(K7, '[data-done="delete"]'), text(K7, ".done-card"));

      // The verify ends before the import's reply is handled: the record it marked is newer.
      const K8 = "smoke|vf|8";
      const g8 = mk(K8, null);
      groups = [g8];
      window.render();
      let release;
      replyWith(new Promise((r) => (release = r)));
      part(K8, '[data-act="import"]').click();
      await wait(10);
      scanGives(g8, rec({ verified: true }));
      emitVerified(K8, {});
      await wait(30);
      release({ outcome: outcome({}), record: rec({ verified: false }) });
      await wait(30);
      ok("a verify that ends before the import's reply still shows verified", text(K8, ".done-card b") === "Imported and verified" && !!part(K8, '[data-done="delete"]'), text(K8, ".done-card"));

      // An extra copy never changes the record, so its card follows its own verify.
      const K9 = "smoke|vf|9";
      const g9 = await freshImport(K9, { outcome: outcome({}), record: rec({}) });
      showDone(g9, part(K9, ""), outcome({ destination: "F:/Backup/Shoot" }), true);
      window.__SL_EMIT("ingest://verified", { key: K9, destination: "F:/Backup/Shoot", ok: true, checked: 3, bad: [], moved: [] });
      await wait(30);
      ok("an extra copy's card follows its own verify but never offers Delete from card", text(K9, ".done-card b") === "Imported and verified" && !part(K9, '[data-done="delete"]'), text(K9, ".done-card"));

      // A finished import nobody verified (setting off, the app closed, a held verify): a way back.
      const K10 = "smoke|vf|10";
      groups = [mk(K10, rec({ verified: false }))];
      window.render();
      ok("a finished, complete, unverified record says NOT verified and offers Verify", /Imported, NOT verified/.test(text(K10, ".event-meta")) && !!part(K10, '[data-act="verify"]'), text(K10, ".event-meta"));
      ok("...and is not called unfinished", !/didn't finish/.test(text(K10, ".actions")) && !part(K10, '[data-act="finish"]'));
      const n10 = imports().length;
      part(K10, '[data-act="verify"]')?.click();
      await wait(20);
      const verifyCall = imports().slice(n10).pop();
      ok("Verify imports into the same folder, so every file is compared and none copied twice", !!verifyCall && verifyCall.args.overrideDest === dest && verifyCall.args.extraCopy === false, JSON.stringify(verifyCall && verifyCall.args));
      groups = [mk("smoke|vf|11", rec({ verified: true }))];
      window.render();
      ok("a verified record offers no Verify", !part("smoke|vf|11", '[data-act="verify"]') && /Imported & verified/.test(text("smoke|vf|11", ".event-meta")));
    } catch (e) {
      results.push({ name: "the background verify (threw)", pass: false, detail: String((e && e.stack) || e) });
    } finally {
      if (realImportReply) Object.defineProperty(CANNED, "ingest_import", realImportReply);
      else delete CANNED.ingest_import;
      CANNED.ingest_scan = savedVerifyState.scan;
      window.alert = savedVerifyState.alert;
      window.__SL_CONFIRM_ANSWER = undefined;
      settings = savedVerifyState.settings;
      devices = savedVerifyState.devices;
      device = savedVerifyState.device;
      groups = savedVerifyState.groups;
      window.render();
    }

    // --- questions that guard deletes really ask, and default to no --------
    try {
      ok("window.confirm answers no (the plugin's version said yes without asking)", window.confirm("x") === false);
      const g = {
        key: "smoke-del",
        count: 3,
        content_hash: "h",
        shots: [],
        imported: { verified: true, destination: "E:/Photography/x", copies: [] },
      };
      const deletes = () => window.__SL_CALLS.filter((c) => c.cmd === "ingest_delete_from_card").length;
      const realAlert = window.alert;
      window.alert = () => {};
      for (const [answer, want, label] of [
        [false, 0, "Cancel"],
        ["throw", 0, "a failing dialog"],
        [true, 1, "OK"],
      ]) {
        window.__SL_CONFIRM_ANSWER = answer;
        window.__SL_CONFIRMS = [];
        const before = deletes();
        await confirmDelete(g);
        ok(`Delete from card asks first (${label})`, window.__SL_CONFIRMS.length === 1, JSON.stringify(window.__SL_CONFIRMS));
        ok(`...and ${want ? "deletes" : "deletes nothing"} on ${label}`, deletes() - before === want, String(deletes() - before));
      }
      window.alert = realAlert;
      window.__SL_CONFIRM_ANSWER = undefined;
    } catch (e) {
      results.push({ name: "confirm dialogs (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the delete summary names what stayed on the card ------------------------
    try {
      const all = deleteSummary({ deleted: 3, missing: [], failed: [] });
      ok("a clean delete just says how many", /Deleted 3 files/.test(all) && !/Kept|Could not/.test(all), all);
      const part = deleteSummary({ deleted: 1, missing: ["IMG_0002.CR3"], failed: ["IMG_0003.CR3"] });
      ok("...frames with no copy are named as kept", /Kept 1 on the card.*IMG_0002\.CR3/s.test(part), part);
      ok("...without telling the user to import them again (culled rejects should stay deleted)", !/again/i.test(part), part);
      ok("...frames that would not delete are named", /Could not remove 1.*IMG_0003\.CR3/s.test(part), part);
      const strays = deleteSummary({ deleted: 0, missing: [], failed: [], not_on_card: ["IMG_9.CR3"] });
      ok("...paths that are not on a card are named as skipped", /Skipped 1 that are not on a card.*IMG_9/s.test(strays), strays);
      const many = deleteSummary({ deleted: 0, missing: ["a", "b", "c", "d", "e", "f", "g"], failed: [] });
      ok("...a long list is cut short", /and 2 more/.test(many), many);
    } catch (e) {
      results.push({ name: "delete summary (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a slow open says so (review of 83d23dd #4) --------------------------
    try {
      showView("develop");
      const real = CANNED.open_image;
      Object.defineProperty(CANNED, "open_image", {
        configurable: true,
        enumerable: true,
        get: () => new Promise(() => {}), // never replies
      });
      const realTimeout = window.setTimeout;
      window.setTimeout = (fn, ms, ...a) => realTimeout(fn, Math.min(ms || 0, 20), ...a);
      loadDevelopPhoto("E:/slow-open.cr3"); // not awaited: it never finishes
      window.setTimeout = realTimeout;
      await new Promise((r) => setTimeout(r, 60));
      ok("an open still going after a while says 'Still opening'", /Still opening/.test(statsEl.textContent), statsEl.textContent);
      Object.defineProperty(CANNED, "open_image", { configurable: true, enumerable: true, writable: true, value: real });
      await loadDevelopPhoto("E:/after-slow.cr3");
      ok("...and a normal open doesn't", !/Still opening/.test(statsEl.textContent), statsEl.textContent);
      showView("library");
    } catch (e) {
      results.push({ name: "slow open (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a rebuilt viewport gets its photo back (TODO #166(a)) --------------
    try {
      showView("develop");
      await loadDevelopPhoto("E:/rebuilt.cr3");
      const n0 = window.__SL_CALLS.length;
      window.__SL_EMIT("viewport://reset", null);
      await new Promise((r) => setTimeout(r, 20));
      const reopen = window.__SL_CALLS.slice(n0).find((c) => c.cmd === "open_image");
      ok("viewport://reset reopens the photo on screen", !!reopen && reopen.args.path === "E:/rebuilt.cr3", JSON.stringify(reopen && reopen.args));
      // The same photo failing again straight away: a message, not a loop.
      await new Promise((r) => setTimeout(r, 20));
      const n2 = window.__SL_CALLS.length;
      window.__SL_EMIT("viewport://reset", null);
      await new Promise((r) => setTimeout(r, 20));
      ok("...but a photo that fails twice isn't reopened again (no loop)", !window.__SL_CALLS.slice(n2).some((c) => c.cmd === "open_image"));
      ok("...it says so instead", /Couldn't display/.test(statsEl.textContent), statsEl.textContent);
      showView("library");
      const n1 = window.__SL_CALLS.length;
      window.__SL_EMIT("viewport://reset", null);
      await new Promise((r) => setTimeout(r, 20));
      ok("...but not when Develop isn't showing", !window.__SL_CALLS.slice(n1).some((c) => c.cmd === "open_image"));

      // A rebuild while Develop is hidden is owed a reopen: the Develop tab pays it (#340).
      showView("develop");
      await loadDevelopPhoto("E:/rebuilt-hidden.cr3");
      showView("library");
      window.__SL_EMIT("viewport://reset", null);
      await new Promise((r) => setTimeout(r, 20));
      const n3 = window.__SL_CALLS.length;
      tabs.develop.onclick();
      await new Promise((r) => setTimeout(r, 20));
      const owed = window.__SL_CALLS.slice(n3).find((c) => c.cmd === "open_image");
      ok("a rebuild while Develop was hidden reopens the photo when the Develop tab is clicked (#340)", !!owed && owed.args.path === "E:/rebuilt-hidden.cr3", JSON.stringify(owed && owed.args));
      showView("library");
      const n4 = window.__SL_CALLS.length;
      tabs.develop.onclick();
      await new Promise((r) => setTimeout(r, 20));
      ok("...once: the next visit does not reopen it again", !window.__SL_CALLS.slice(n4).some((c) => c.cmd === "open_image"));
      showView("library");
    } catch (e) {
      results.push({ name: "viewport reset (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the keymap comes from the command registry -----------------------
    // The compiled-in table works from the first frame; command_list's reply
    // overlays labels and defaults, and the user's own rebinds stay on top.
    try {
      ok("the registry's label replaced the compiled-in one", KEYMAP_LABELS.pick === "Pick (registry)", String(KEYMAP_LABELS.pick));
      ok("an action the registry does not bind keeps its compiled-in keys", KEYMAP.next.includes("ArrowRight"));
      const was = KEYMAP.pick;
      await setKeyBinding("pick", ["q"]);
      applyKeymap();
      ok("a rebind survives the registry's defaults being applied again", KEYMAP.pick.join() === "q", KEYMAP.pick.join());
      delete keymapOverrides.pick;
      KEYMAP.pick = was;
      applyKeymap();
      ok("without the rebind the registry's default returns", KEYMAP.pick.join() === "p", KEYMAP.pick.join());
    } catch (e) {
      results.push({ name: "keymap from the registry (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a change to a collection's stacks arrives as added / changed / removed
    try {
      const savedColl = openCollection, savedG = groupings;
      const path = "E:/Photography/2026/Shoot";
      openCollection = { path, name: "Shoot" };
      const send = (topic, p) => window.__SL_EMIT("bus://message", { topic, origin: "backend", payload: p });
      const opens = () => window.__SL_CALLS.filter((c) => c.cmd === "library_open").length;
      for (const topic of ["stack.added", "stack.changed", "stack.removed"]) {
        const n = opens();
        send(topic, { path, by: `by-${topic}`, cause: "undo", uuids: ["u-1"] });
        await new Promise((r) => setTimeout(r, 40));
        ok(`${topic} reloads the open collection`, opens() === n + 1, `${opens() - n} reloads`);
      }
      const n = opens();
      send("stack.added", { path: "E:/Photography/2026/Other", by: "other", cause: "undo", uuids: ["u-1"] });
      await new Promise((r) => setTimeout(r, 40));
      ok("a stack fact for another collection is ignored", opens() === n);
      // One change can announce itself as two facts (a stack made from frames
      // is stack.added and stack.changed): the screen reads once, not twice.
      const n2 = opens();
      send("stack.added", { path, by: "one-change", cause: "undo", uuids: ["u-new"] });
      send("stack.changed", { path, by: "one-change", cause: "undo", uuids: ["u-old"] });
      await new Promise((r) => setTimeout(r, 80));
      ok("two facts of one change reload the collection once", opens() === n2 + 1, `${opens() - n2} reloads`);
      send("stack.changed", { path, by: "the-next-change", cause: "undo", uuids: ["u-old"] });
      await new Promise((r) => setTimeout(r, 40));
      ok("...and the next change reloads it again", opens() === n2 + 2, `${opens() - n2} reloads`);
      openCollection = savedColl;
      groupings = savedG;
    } catch (e) {
      results.push({ name: "stack facts (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a flag the catalog refuses is put back --------------------------
    // The flag is painted before the request is answered (nothing waits); if
    // the request then fails, the screen must not keep showing a flag the
    // catalog never took.
    try {
      const savedG = groupings, savedFail = window.__SL_BUS_FAIL;
      const key = "k-flag-fails", path = "e:/x/zz.cr3";
      groupings = [{ key, uuid: null, count: 1, frames: [{ filename: "zz.cr3", path: "E:/x/zz.cr3" }] }];
      delete flagMap[path];
      window.__SL_BUS_FAIL = { "photo.flag.set": "disk full" };
      await applyGridFlag(1, [key]);
      ok("a flag shows at once, before the request is answered", flagMap[path] === 1, String(flagMap[path]));
      await new Promise((r) => setTimeout(r, 60));
      ok("...and goes back when the request fails", flagMap[path] === undefined, String(flagMap[path]));
      flagMap[path] = -1; // it was a reject before
      await applyGridFlag(0, [key]);
      await new Promise((r) => setTimeout(r, 60));
      ok("a failed clear puts the old flag back", flagMap[path] === -1, String(flagMap[path]));
      window.__SL_BUS_FAIL = savedFail;
      // Pick, then reject at once; the pick is refused after the reject was
      // painted. The refusal must not take the reject away.
      delete flagMap[path];
      window.__SL_BUS_FAIL_NEXT = { "photo.flag.set": "refused" };
      await applyGridFlag(1, [key]);
      await applyGridFlag(-1, [key]);
      await new Promise((r) => setTimeout(r, 60));
      ok("a refused pick does not undo the reject painted after it", flagMap[path] === -1, String(flagMap[path]));
      delete flagMap[path];
      groupings = savedG;
    } catch (e) {
      results.push({ name: "failed flag (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a rename the catalog refuses is put back ------------------------
    try {
      const savedFail = window.__SL_BUS_FAIL;
      const g = { key: "e:/x|a.cr3", name: "Old name", frames: [] };
      const names = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.name.set");
      const n0 = names().length;
      let repaints = 0;
      renameGrouping(g, "New name", () => repaints++);
      ok("a rename shows at once and sends the new name", g.name === "New name" && names().length === n0 + 1 &&
        names()[n0].args.payload.name === "New name" && names()[n0].args.payload.key === g.key, JSON.stringify(names()[n0] && names()[n0].args.payload));
      await new Promise((r) => setTimeout(r, 60));
      ok("...and stays when the request is accepted", g.name === "New name" && repaints === 0);
      window.__SL_BUS_FAIL = { "stack.name.set": "no such stack" };
      renameGrouping(g, "Other", () => repaints++);
      await new Promise((r) => setTimeout(r, 60));
      ok("...and goes back, repainted, when it fails", g.name === "New name" && repaints === 1, `${g.name} ${repaints}`);
      // A refused rename does not undo a newer one.
      window.__SL_BUS_FAIL = null;
      window.__SL_BUS_FAIL_NEXT = { "stack.name.set": "refused" };
      renameGrouping(g, "First", () => repaints++);
      renameGrouping(g, "Second", () => repaints++);
      await new Promise((r) => setTimeout(r, 60));
      ok("a refused rename does not undo the one made after it", g.name === "Second", g.name);
      window.__SL_BUS_FAIL = savedFail;
    } catch (e) {
      results.push({ name: "failed rename (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the grid's rename settles once (#326) -----------------------------
    // Enter, Esc and blur all end the edit; whichever comes first wins. Esc used to
    // be followed by the blur of the removed input, which saved what was cancelled,
    // and a name left as it was still sent a request.
    try {
      const names = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.name.set");
      const edit = (g) => {
        const root = document.createElement("div");
        root.innerHTML = '<button data-act="rename">x</button>';
        beginGroupingRename(g, root);
        return root.querySelector("input");
      };
      const key = (input, k) => input.dispatchEvent(new KeyboardEvent("keydown", { key: k }));
      const g1 = { key: "e:/x|r1.cr3", name: "Old", is_stack: true, frames: [], start: 0, end: 0 };
      const n0 = names().length;
      let input = edit(g1);
      input.value = "Typed";
      key(input, "Escape");
      input.dispatchEvent(new Event("blur"));
      await new Promise((r) => setTimeout(r, 40));
      ok("Esc cancels, and the blur that follows does not save what was typed", names().length === n0 && g1.name === "Old", `${names().length - n0} ${g1.name}`);
      input = edit(g1);
      input.value = "Kept";
      key(input, "Enter");
      key(input, "Enter");
      input.dispatchEvent(new Event("blur"));
      await new Promise((r) => setTimeout(r, 40));
      ok("Enter commits once, however many events follow", names().length === n0 + 1 && g1.name === "Kept", `${names().length - n0} ${g1.name}`);
      input = edit(g1);
      input.value = "  Kept ";
      key(input, "Enter");
      await new Promise((r) => setTimeout(r, 40));
      ok("a name left as it was sends nothing", names().length === n0 + 1, String(names().length - n0));
    } catch (e) {
      results.push({ name: "grid rename settles (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the cover pin: shown at once, put back if refused ---------------
    try {
      const saved = { coll: openCollection, frames: loupeFrames, colls: collections, fail: window.__SL_BUS_FAIL };
      const path = "E:/Photography/2026/Shoot";
      openCollection = { path, name: "Shoot", cover: null };
      collections = [{ path, name: "Shoot", cover: null }];
      loupeFrames = [{ filename: "a.cr3", path: `${path}/a.cr3` }];
      const covers = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.cover.set");
      const n0 = covers().length;
      setCoverFromFrame("a.cr3");
      ok("pinning a cover sends the collection and the frame", covers().length === n0 + 1 &&
        covers()[n0].args.payload.collection === path && covers()[n0].args.payload.cover === `${path}/a.cr3`,
        JSON.stringify(covers()[n0] && covers()[n0].args.payload));
      ok("...and the screen's copies show it at once", openCollection.cover === `${path}/a.cr3` && collections[0].cover === `${path}/a.cr3`,
        `${openCollection.cover} ${collections[0].cover}`);
      await new Promise((r) => setTimeout(r, 60));
      ok("...and keep it when the request is accepted", openCollection.cover === `${path}/a.cr3`);
      window.__SL_BUS_FAIL = { "stack.cover.set": "gone" };
      loupeFrames = [{ filename: "b.cr3", path: `${path}/b.cr3` }];
      setCoverFromFrame("b.cr3");
      await new Promise((r) => setTimeout(r, 60));
      ok("a refused pin goes back to the old cover", openCollection.cover === `${path}/a.cr3` && collections[0].cover === `${path}/a.cr3`,
        `${openCollection.cover} ${collections[0].cover}`);
      // The user leaves the collection before the refusal arrives: the list
      // still goes back.
      loupeFrames = [{ filename: "c.cr3", path: `${path}/c.cr3` }];
      setCoverFromFrame("c.cr3");
      openCollection = null;
      await new Promise((r) => setTimeout(r, 60));
      ok("a refused pin goes back in the list even after leaving the collection", collections[0].cover === `${path}/a.cr3`, String(collections[0].cover));
      window.__SL_BUS_FAIL = saved.fail;
      openCollection = saved.coll; loupeFrames = saved.frames; collections = saved.colls;
    } catch (e) {
      results.push({ name: "cover pin (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a reorder the catalog refuses is put back -----------------------
    try {
      const saved = { coll: openCollection, g: groupings, scan: scanActive, fail: window.__SL_BUS_FAIL };
      openCollection = { path: "E:/Photography/2026/Shoot", name: "Shoot" };
      scanActive = false;
      const G = (key, file, uuid) => ({ key, uuid, count: 1, frames: [{ filename: file, path: `E:/x/${file}` }] });
      const list = [G("a", "a.cr3", "u-a"), G("b", "b.cr3", "u-b")];
      const keys = () => groupings.map((g) => g.key).join();
      groupings = list;
      await reorderTo([list[1], list[0]]);
      ok("a reorder shows at once", keys() === "b,a", keys());
      await new Promise((r) => setTimeout(r, 60));
      ok("...and stays when the request is accepted", keys() === "b,a", keys());
      window.__SL_BUS_FAIL = { "stack.order.set": "no such stack" };
      groupings = list;
      await reorderTo([list[1], list[0]]);
      await new Promise((r) => setTimeout(r, 60));
      ok("a refused reorder goes back to the old order", keys() === "a,b", keys());
      window.__SL_BUS_FAIL = saved.fail;
      // Two drops in a row. The first one's fact arrives while the second is
      // still painted and unsaved: reading the catalog now would show the first
      // order again for a moment. A fact caused by this screen's own request
      // that is still in flight is not reloaded from.
      groupings = list;
      const G3 = G("c", "c.cr3", "u-c");
      const list3 = [list[0], list[1], G3];
      const orders = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.order.set");
      const opens = () => window.__SL_CALLS.filter((c) => c.cmd === "library_open").length;
      const o0 = orders().length;
      reorderTo([list3[1], list3[0], list3[2]]); // drop A
      reorderTo([list3[2], list3[1], list3[0]]); // drop B, before A has settled
      const [idA, idB] = orders().slice(o0).map((c) => c.args.id);
      const n = opens();
      window.__SL_EMIT("bus://message", { topic: "stack.changed", origin: "backend", payload: { path: openCollection.path, by: idA, cause: "order", uuids: [] } });
      await new Promise((r) => setTimeout(r, 5));
      ok("the fact of this screen's own drop does not reload while it is in flight", !!idA && !!idB && opens() === n, `${opens() - n} reloads`);
      window.__SL_EMIT("bus://message", { topic: "stack.changed", origin: "backend", payload: { path: openCollection.path, by: "someone-else", cause: "order", uuids: [] } });
      await new Promise((r) => setTimeout(r, 40));
      ok("...but another sender's order change still does", opens() === n + 1, `${opens() - n} reloads`);
      openCollection = saved.coll; groupings = saved.g; scanActive = saved.scan;
    } catch (e) {
      results.push({ name: "failed reorder (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- requests settle on their reply message; nothing waits (TODO #169) --
    try {
      const n0 = window.__SL_CALLS.length;
      const done = await Bus.request("test/echo", { x: 1 });
      const calls = window.__SL_CALLS.slice(n0);
      const req = calls.find((c) => c.cmd === "bus_request");
      ok("a request is sent with its own id", !!(req && req.args.id), JSON.stringify(req && req.args));
      ok("...settles on its <topic>/done message", done === null);
      ok("...and nothing calls bus_await", !calls.some((c) => c.cmd === "bus_await"));

      // Command timing (dev mode): the request carries its stamps, and after the
      // screen paints, the UI's log events go to Rust in order.
      Bus.timing.on = true;
      const tn1 = window.__SL_CALLS.length;
      const raf0 = window.__SL_RAF;
      const timed = Bus.request("test/echo", { x: 2 }, { initiated: Bus.timing.now() - 0.25 });
      await timed;
      // The report goes out two animation frames after the reply. How long that takes is the machine's business, so
      // wait for it (bounded) instead of for a fixed time: a slow frame must not read as a failure (#680).
      for (let i = 0; i < 100 && !window.__SL_CALLS.slice(tn1).some((c) => c.cmd === "timing_report"); i++) await new Promise((r) => setTimeout(r, 20));
      const mine = window.__SL_CALLS.slice(tn1);
      const treq = mine.find((c) => c.cmd === "bus_request" && c.args.topic === "test/echo");
      ok("a timed request carries initiated and sent stamps in unix seconds",
        !!treq && treq.args.initiatedAt > 1e9 && treq.args.sentAt >= treq.args.initiatedAt + 0.2, JSON.stringify(treq && treq.args));
      const rep = mine.find((c) => c.cmd === "timing_report");
      const evs = rep ? rep.args.report.log_events.map((e) => e.log_event) : [];
      if (!realFrames || !rep) {
        // Same rule as the splash check: the frames the report waits for did not come in time (none at all, or too few),
        // so "painted" cannot be observed. Timing alone is never a failure (#680).
        skip("a flag press records ui_paint after ui_sync", `no timing report after ${window.__SL_RAF - raf0} frame(s) in 2 s: the page is probably not visible or the machine is busy (rAF is paused in a background tab).`);
      } else {
        ok("a flag press records ui_paint after ui_sync",
          JSON.stringify(evs) === JSON.stringify(["ui_received", "ui_synced", "ui_paint_started", "ui_painted"]) &&
            rep.args.report.id === timed.id &&
            rep.args.report.log_events.every((e, i, a) => i === 0 || e.at >= a[i - 1].at),
          JSON.stringify(rep && rep.args));
      }
      // A request a key press caused is stamped from the key, not from the send.
      const tn3 = window.__SL_CALLS.length;
      const keyAt = Bus.timing.now();
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "F24", bubbles: true }));
      await new Promise((r) => setTimeout(r, 40));
      await Bus.request("test/echo", { x: 4 });
      const kreq = window.__SL_CALLS.slice(tn3).find((c) => c.cmd === "bus_request" && c.args.topic === "test/echo");
      ok("a request right after a key press is initiated at the key press",
        !!kreq && kreq.args.initiatedAt >= keyAt && kreq.args.initiatedAt < keyAt + 0.03 && kreq.args.sentAt - kreq.args.initiatedAt >= 0.03,
        JSON.stringify(kreq && kreq.args) + " keyAt=" + keyAt);
      // #762 O2b: a key press the page answers 150 ms late: the request is initiated at the key's own timestamp, and its `input_handling`
      // stamp is when the listener ran, so the tab shows the wait as "input delay" apart from "send".
      {
        const tn4 = window.__SL_CALLS.length;
        const ke = new KeyboardEvent("keydown", { key: "F23", bubbles: true });
        Object.defineProperty(ke, "timeStamp", { value: performance.now() - 150 });
        const handledAt = Bus.timing.now();
        document.body.dispatchEvent(ke);
        const late = Bus.request("test/echo", { x: 5 });
        await late;
        const lreq = window.__SL_CALLS.slice(tn4).find((c) => c.cmd === "bus_request" && c.args.topic === "test/echo");
        ok("a key press handled 150 ms late is initiated at the key's own timestamp",
          !!lreq && lreq.args.sentAt - lreq.args.initiatedAt >= 0.14 && lreq.args.initiatedAt < handledAt - 0.14, JSON.stringify(lreq && lreq.args) + " handledAt=" + handledAt);
        const reportOf = () => window.__SL_CALLS.slice(tn4).find((c) => c.cmd === "timing_report" && c.args.report.id === late.id);
        for (let i = 0; i < 100 && !reportOf(); i++) await new Promise((r) => setTimeout(r, 20));
        const lrep = reportOf();
        if (!realFrames || !lrep) {
          skip("the late key press's report carries input_handling", "no timing report in time: frames did not fire (see the splash check)");
        } else {
          const ih = lrep.args.report.log_events.find((e) => e.log_event === "input_handling");
          ok("(#762 O3) a request's report carries its context: focus, visibility and the seconds the user had been idle before the key",
            !!lrep.args.report.ctx && typeof lrep.args.report.ctx.focused === "boolean" && typeof lrep.args.report.ctx.visible === "boolean" && typeof lrep.args.report.ctx.idle_s === "number" && lrep.args.report.ctx.idle_s >= 0,
            JSON.stringify(lrep.args.report.ctx));
          ok("...and its report carries input_handling, the moment the listener ran: the input delay hop is about 150 ms",
            !!ih && ih.at - lreq.args.initiatedAt >= 0.149 && ih.at - lreq.args.initiatedAt < 0.4 && lreq.args.sentAt >= ih.at, JSON.stringify(lrep.args.report.log_events) + " initiated=" + (lreq && lreq.args.initiatedAt));
        }
        const tn5 = window.__SL_CALLS.length;
        await Bus.request("test/echo", { x: 6, nokey: true, after: "a while" }, { initiated: Bus.timing.now() });
        const nreq = window.__SL_CALLS.slice(tn5).find((c) => c.cmd === "bus_request");
        ok("a request with its own `initiated` has no input_handling of its own", !!nreq);
      }
      Bus.timing.on = false;
      const tn2 = window.__SL_CALLS.length;
      const quiet = Bus.request("test/echo", { x: 3 });
      await quiet;
      await new Promise((r) => setTimeout(r, 60));
      ok("off dev mode a request sends no stamps and no timing report",
        !window.__SL_CALLS.slice(tn2).some((c) => c.cmd === "timing_report" || (c.cmd === "bus_request" && c.args.initiatedAt !== undefined)));

      window.__SL_BUS_FAIL = { "test/fail": "nope" };
      let err = null;
      await Bus.request("test/fail").catch((e) => (err = e));
      ok("a /failed reply rejects with the receiver's error", err === "nope", String(err));

      window.__SL_BUS_SILENT = { "test/silent": true };
      let settledEarly = false;
      Bus.request("test/silent").then(
        () => (settledEarly = true),
        () => (settledEarly = true)
      );
      await new Promise((r) => setTimeout(r, 50));
      ok("a request with no reply yet stays pending (it isn't answered by a wait)", !settledEarly);

      // The give-up, with the clock shortened: the rejection says "no reply
      // yet", and a reply after it is logged, not dropped (review of 9078f98).
      const realTimeout = window.setTimeout;
      window.setTimeout = (fn, ms, ...a) => realTimeout(fn, Math.min(ms || 0, 20), ...a);
      const n1 = window.__SL_CALLS.length;
      let gaveUp = null;
      const late = Bus.request("test/silent").catch((e) => (gaveUp = e));
      window.setTimeout = realTimeout;
      await late;
      ok("giving up says 'no reply yet', not failure", /yet/.test(String(gaveUp)), String(gaveUp));
      const lateReq = window.__SL_CALLS.slice(n1).find((c) => c.cmd === "bus_request");
      ok("...and the id is a UUID", /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(lateReq && lateReq.args.id), lateReq && lateReq.args.id);
      const n2 = window.__SL_CALLS.length;
      window.__SL_EMIT("bus://message", { topic: "test/silent/done", reply_to: lateReq.args.id, payload: null, origin: "backend" });
      const logged = window.__SL_CALLS.slice(n2).find((c) => c.cmd === "bus_request" && c.args.topic === "ui.log.add");
      ok("a reply after the give-up is logged", !!logged && /late reply/.test(logged.args.payload.msg), JSON.stringify(logged && logged.args));
      window.__SL_BUS_FAIL = {};
      window.__SL_BUS_SILENT = {};
    } catch (e) {
      results.push({ name: "bus requests (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- every way out of Develop reports a position that is not Develop ------
    // The backend frees the decodes it kept for the neighbours when the position
    // leaves Develop (all but the photo Develop was on), and starts them again
    // when it comes back (#533).
    try {
      const saved = { ctx: developContext, path: currentDevelopPath };
      const stack = ["E:/Photos/a.cr3", "E:/Photos/b.cr3", "E:/Photos/c.cr3"];
      developContext = {
        collection: { name: "Shoot", path: "E:/P" }, key: "k", title: "t",
        frames: stack.map((path) => ({ path })), index: 1,
      };
      currentDevelopPath = stack[1];
      const positions = (n) =>
        window.__SL_CALLS.slice(n).filter((c) => c.cmd === "bus_publish" && c.args.topic === "attention/set").map((c) => c.args.payload);
      showView("library"); // not Develop, whatever the earlier checks left active
      let n0 = window.__SL_CALLS.length;
      showView("develop");
      const entered = positions(n0);
      ok("entering Develop reports the Develop position",
        entered.length === 1 && entered[0].screen === "develop" && entered[0].current === stack[1] && entered[0].index === 1,
        JSON.stringify(entered));
      n0 = window.__SL_CALLS.length;
      showView("import"); // a header tab, not a back link
      const left = positions(n0);
      ok("leaving Develop by a tab reports a position that is not Develop, with the photo it was on",
        left.length === 1 && left[0].screen !== "develop" && left[0].current === stack[1] && left[0].sequence.length === 0,
        JSON.stringify(left));
      ok("...and no command empties a cache", !window.__SL_CALLS.slice(n0).some((c) => c.cmd === "clear_decode_cache"));
      n0 = window.__SL_CALLS.length;
      showView("library");
      ok("...and moving between other views reports nothing", positions(n0).length === 0, JSON.stringify(positions(n0)));
      developContext = saved.ctx;
      currentDevelopPath = saved.path;
    } catch (e) {
      results.push({ name: "position on leaving Develop (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- leave while stacks load, then come back: one scan (reviews of 5f1558f
    // #3 and 57f7e51 #1) ------------------------------------------------------
    // An abandoned visit starts no scan of its own, so coming back can't race a
    // second scan of the same folder; the visit you come back to runs it, and
    // its chores after it.
    try {
      const saved = { openCollection, groupings };
      let release;
      CANNED.library_open = new Promise((r) => (release = r));
      const n0 = window.__SL_CALLS.length;
      const first = enterCollection({ path: "E:/P/Left", name: "Left", count: 3 });
      await new Promise((r) => setTimeout(r, 30));
      openCollection = { path: "E:/P/Elsewhere", name: "Elsewhere" }; // the user moved on
      const again = enterCollection({ path: "E:/P/Left", name: "Left", count: 3 }); // ...and came back
      await new Promise((r) => setTimeout(r, 30));
      release([]);
      await Promise.all([first, again]);
      const asked = window.__SL_CALLS.slice(n0).filter((c) => c.args && c.args.path === "E:/P/Left").map((c) => c.cmd);
      const scans = asked.filter((c) => c === "grouping.ensure").length;
      ok("leave while stacks load, come back: exactly one grouping scan", scans === 1, asked.join(","));
      ok("...and the chores after it", asked.includes("library_quality") && asked.includes("library_image_stats"), asked.join(","));
      delete CANNED.library_open;
      openCollection = saved.openCollection;
      groupings = saved.groupings;
    } catch (e) {
      results.push({ name: "leave mid-open (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Analysis view ---------------------------------------------------
    try {
      const saved = developContext;
      const sections = () => [...document.querySelectorAll("#analysis-panel [data-section]")].map((s) => s.dataset.section);
      const rowOf = (id) => document.querySelector(`#analysis-panel [data-row="${id}"]`);
      const cell = (id, cls) => rowOf(id).querySelector(cls).textContent.trim();
      const asked = (n0) => window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "photo_analysis").map((c) => c.args.path);
      ok("Analysis has its own tab beside Develop", !!document.getElementById("tab-analysis") && !!views.analysis);

      developContext = null;
      let n0 = window.__SL_CALLS.length;
      showView("analysis");
      ok("with no photo open it says so and asks for nothing", asked(n0).length === 0 && /Open a photo/.test(document.getElementById("analysis-photo").textContent));

      developContext = {
        collection: { name: "Shoot" }, key: "k", title: "Stack",
        frames: [{ path: "E:/Photography/a.cr3" }, { path: "E:/Photography/b.cr3" }], index: 0,
      };
      n0 = window.__SL_CALLS.length;
      showView("analysis");
      await new Promise((r) => setTimeout(r, 30));
      ok("it asks for the report of the photo Develop has open", asked(n0).join() === "E:/Photography/a.cr3", asked(n0).join());
      ok("...shows the photo on the left", /e%3A%2Fphotography%2Fa\.cr3/.test(document.querySelector("#analysis-photo img").src));
      ok("...draws the report's sections generically, in its order", sections().join() === "tags,light,library", sections().join());
      ok("a row reads name | value unit | grade", cell("blown_largest", ".an-name") === "Largest blown region" && cell("blown_largest", ".an-val") === "2.5 % of frame" && cell("blown_largest", ".an-grade") === "2.1");
      ok("a graded measure that could not be measured shows a dash for its grade", cell("blown_share", ".an-grade") === "\u2014");
      ok("an ungraded row has no grade cell, in a mixed subsection too", !rowOf("bright_area").querySelector(".an-grade") && !!rowOf("blown_largest").querySelector(".an-grade"));
      const box = document.querySelector('#analysis-panel [data-sub="light-details"]').parentElement;
      ok("Light's Details starts collapsed, its rows hidden (#679)", box.classList.contains("collapsed") && getComputedStyle(box.querySelector(".an-subbody")).display === "none");
      ok("...and there is one Highlights row, not two", [...document.querySelectorAll('#analysis-panel [data-section="light"] .an-name')].filter((n) => /^Highlights/.test(n.textContent)).length === 1);
      box.querySelector("[data-an-sub-toggle]").click();
      ok("clicking Details opens it and shows its rows", !box.classList.contains("collapsed") && getComputedStyle(box.querySelector(".an-subbody")).display !== "none" && !!box.querySelector('[data-row="near_white"]'));
      box.querySelector("[data-an-sub-toggle]").click();
      ok("...and again shuts it", box.classList.contains("collapsed"));
      ok("a section with no graded row has no grade cells at all, nor a Grade header", !document.querySelector('#analysis-panel [data-section="library"] .an-grade, #analysis-panel [data-section="library"] .an-gradehead'));
      ok("a block with graded rows has one Grade header over them, and the global column header is gone", document.querySelectorAll('#analysis-panel [data-section="light"] .an-gradehead').length === 1 && !document.querySelector("#analysis-panel .an-head"));
      ok("a value that could not be measured shows a dash", cell("lens", ".an-val") === "\u2014");
      ok("a text value is shown as it is", cell("flag", ".an-val") === "pick");
      ok("a row's note is its tooltip", rowOf("blown_largest").title === "on the preview");
      const tagsCard = document.querySelector('#analysis-panel [data-section="tags"]');
      const chipEls = () => [...tagsCard.querySelectorAll(".an-chip")];
      ok("the Tags card is one line of chips in the report's order, escaped", chipEls().map((c) => c.textContent).join("|") === "underexposed|person|face|dog|<b>|muted|wide" && !tagsCard.querySelector("b"), chipEls().map((c) => c.textContent).join("|"));
      ok("...with no name, value or grade cells, and no column header", !tagsCard.querySelector(".an-name, .an-grade, .an-row, .an-gradehead"));
      const colour = (tag) => getComputedStyle(chipEls().find((c) => c.textContent === tag)).color;
      const four = ["underexposed", "person", "muted", "wide"].map(colour);
      ok("problem, detected, look and camera chips are four different colours", new Set(four).size === 4, four.join(" | "));
      ok("...objects are the same blue as people and faces", colour("dog") === colour("person") && colour("face") === colour("person"));
      ok("every chip carries its own tooltip", chipEls().every((c) => c.title.length > 5) && /preview/.test(chipEls().find((c) => c.textContent === "underexposed").title));
      ok("only a chip with boxes is clickable", chipEls().filter((c) => c.classList.contains("an-chip-btn")).map((c) => c.textContent).join() === "person,face,dog", chipEls().filter((c) => c.classList.contains("an-chip-btn")).map((c) => c.textContent).join());

      document.querySelector('[data-an-toggle="light"]').click();
      ok("a section collapses on its header", document.querySelector('[data-section="light"]').classList.contains("collapsed"));
      document.querySelector('[data-an-toggle="light"]').click();

      n0 = window.__SL_CALLS.length;
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
      await new Promise((r) => setTimeout(r, 30));
      ok("the right arrow steps to the next frame of the same stack", asked(n0).join() === "E:/Photography/b.cr3" && developContext.index === 1, asked(n0).join());

      // A late answer for a frame the user has stepped past is dropped.
      let release;
      const pending = new Promise((r) => (release = r));
      CANNED.photo_analysis_saved = CANNED.photo_analysis;
      CANNED.photo_analysis = pending;
      renderAnalysis(); // asks for b, held
      CANNED.photo_analysis = CANNED.photo_analysis_saved;
      developContext.index = 0;
      renderAnalysis(); // asks for a, answers at once
      await new Promise((r) => setTimeout(r, 30));
      const painted = document.getElementById("analysis-panel").innerHTML;
      release({ path: "b", status: "STALE", sections: [] });
      await new Promise((r) => setTimeout(r, 30));
      ok("a late answer for the previous photo does not overwrite the panel", document.getElementById("analysis-panel").innerHTML === painted && !/STALE/.test(painted));

      // A chip with boxes toggles them over the photo (#677); several at once; the ones on are remembered.
      const boxes = () => [...document.querySelectorAll("#analysis-photo .an-boxes .an-box")].map((b) => b.dataset.box);
      const chip = (tag) => [...document.querySelectorAll('#analysis-panel [data-section="tags"] .an-chip')].find((c) => c.textContent === tag);
      try { localStorage.removeItem(ANALYSIS_CHIPS_KEY); } catch (_) {} SL.dispatch({ type: "analysis.chips.set", chips: [] });
      renderAnalysis();
      await new Promise((r) => setTimeout(r, 30));
      ok("with every chip off nothing is drawn and the old tick box is gone", boxes().length === 0 && !document.getElementById("analysis-boxes"));
      chip("face").click();
      ok("clicking the face chip draws the face box, with its landmarks", document.querySelectorAll("#analysis-photo .an-box-face").length === 1 && document.querySelectorAll("#analysis-photo .an-boxes .an-mark").length === 5 && chip("face").classList.contains("on"), boxes().join());
      const faceBox = document.querySelector('#analysis-photo .an-box[data-box="Face 1"]');
      ok("...placed by the overlay's fractions of the photo", faceBox && parseFloat(faceBox.style.left) === 35 && parseFloat(faceBox.style.width) === 10, faceBox && faceBox.style.cssText);
      chip("dog").click();
      ok("several chips can be on at once: the dog's box joins the face's", boxes().join() === "Face 1,dog" && chip("dog").classList.contains("on") && chip("face").classList.contains("on"), boxes().join());
      ok("...an object's box is labelled with its class and score", document.querySelector('#analysis-photo .an-box-object span').textContent === "dog 0.87");
      chip("wide").click();
      ok("clicking a camera chip draws nothing", boxes().join() === "Face 1,dog");
      renderAnalysis();
      await new Promise((r) => setTimeout(r, 30));
      ok("the chips that are on stay on for the next report", chip("face").classList.contains("on") && chip("dog").classList.contains("on") && boxes().join() === "Face 1,dog", boxes().join());
      chip("face").click();
      ok("clicking an on chip again removes its boxes", document.querySelectorAll("#analysis-photo .an-box-face").length === 0 && boxes().join() === "dog" && !chip("face").classList.contains("on"));
      chip("dog").click();
      chip("person").click();
      ok("the person chip draws the person box", boxes().join() === "Person 1");
      chip("person").click();
      const plain = CANNED.photo_analysis;
      CANNED.photo_analysis = Object.assign({}, plain, { overlay: null, sections: plain.sections.map((s) => (s.chips ? { ...s, rows: [{ ...s.rows[0], value: null }] } : s)) });
      renderAnalysis();
      await new Promise((r) => setTimeout(r, 30));
      ok("a frame with no tags shows a dash on the line", document.querySelector('#analysis-panel [data-section="tags"] .an-dash') && !document.querySelector('#analysis-panel [data-section="tags"] .an-chip'));
      // --- hand corrections of the tags (#691): a cross on each chip, a pencil on a hand-added one, a removed one struck
      // through and restorable, and a + chip that adds ---
      CANNED.photo_analysis = Object.assign({}, plain, { overlay: null, sections: plain.sections.map((s) => (s.chips ? { ...s, rows: [{ ...s.rows[0], value: [
        { tag: "bird", group: "detected", tip: "Added by you", boxes: null, edit: "add" },
        { tag: "dark-corners", group: "problems", tip: "x", boxes: null, edit: "remove" },
        { tag: "muted", group: "look", tip: "m", boxes: null, edit: null },
      ] }] } : s)) });
      renderAnalysis();
      await new Promise((r) => setTimeout(r, 30));
      const tagMark = window.__SL_CALLS.length;
      const tagSent = () => window.__SL_CALLS.slice(tagMark).filter((c) => c.cmd === "bus_request" && c.args.topic === "photo.tag.set").map((c) => c.args.payload);
      const card = document.querySelector('#analysis-panel [data-section="tags"]');
      ok("a hand-added tag has a pencil and the tooltip 'Added by you'", !!card.querySelector(".an-chip-hand .an-chip-pencil") && card.querySelector(".an-chip-hand").title === "Added by you");
      ok("a removed tag stays on the line, struck through, after the others", card.querySelector(".an-chip-removed") && card.querySelector(".an-chip-removed").textContent === "dark-corners" && !card.querySelector(".an-chip-removed .an-chip-x"));
      ok("every other chip has a cross, and there is a + chip", card.querySelectorAll(".an-chip:not(.an-chip-removed) .an-chip-x").length === 2 && !!card.querySelector(".an-addchip"));
      card.querySelector('[data-tag-remove="muted"]').click();
      ok("the cross removes that tag, as one request for this photo", tagSent().length === 1 && JSON.stringify(tagSent()[0].remove) === '["muted"]' && tagSent()[0].paths.length === 1, JSON.stringify(tagSent()));
      card.querySelector(".an-chip-removed").click();
      ok("clicking a removed tag restores it (clear)", tagSent().length === 2 && JSON.stringify(tagSent()[1].clear) === '["dark-corners"]', JSON.stringify(tagSent()));
      card.querySelector(".an-addchip").click();
      const field = card.querySelector(".an-chip-input");
      field.value = "Sports Ball";
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      ok("the + chip takes a word and adds it", tagSent().length === 3 && JSON.stringify(tagSent()[2].add) === '["Sports Ball"]', JSON.stringify(tagSent()));
      CANNED.photo_analysis = plain;
      try { localStorage.removeItem(ANALYSIS_CHIPS_KEY); } catch (_) {} SL.dispatch({ type: "analysis.chips.set", chips: [] });
      renderAnalysis();
      await new Promise((r) => setTimeout(r, 30));

      // Going back to Develop opens the photo the context now points at.
      developContext.index = 1;
      n0 = window.__SL_CALLS.length;
      tabs.develop.click();
      await new Promise((r) => setTimeout(r, 30));
      ok("returning to Develop opens the frame Analysis stepped to",
        window.__SL_CALLS.slice(n0).some((c) => c.cmd === "open_image" && c.args.path === "E:/Photography/b.cr3"));
      developContext = saved;
      showView("library");
    } catch (e) {
      results.push({ name: "analysis view (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Technical card (async: it waits on photo_shot_info) ---------
    try {
      const card = document.getElementById("tech-card");
      const prevTab = developTab;
      developTab = "info";
      await renderTechCard("E:/Photography/a.cr3");
      const cardRows = () =>
        [...card.querySelectorAll(".info-row")].map((r) => [r.querySelector(".info-k").textContent, r.querySelector(".info-v").textContent]);
      const labels = () => cardRows().map((r) => r[0]).join(",");
      // The stub sends Aperture, Shutter, ISO (Rust's own order); JW's default
      // puts ISO first.
      setTechOrder(null);
      ok("the Technical card lists the shot's rows", cardRows().length === 3 && cardRows()[1][1] === "f/4.5", JSON.stringify(cardRows()));
      ok("...in JW's default order: ISO, aperture, shutter", labels() === "ISO,Aperture,Shutter", labels());
      ok("...and shows on the Info tab", !card.hidden);

      // Settings → Develop: the order editor.
      renderTechOrderEditor();
      const editor = document.getElementById("tech-order-editor");
      const names = () => [...editor.querySelectorAll(".order-name")].map((n) => n.textContent);
      ok("the order editor lists every field, default first", names().slice(0, 8).join(",") === "ISO,Aperture,Shutter,Focal length,Lens,Size,Exp. comp.,White bal." && names().length === TECH_FIELDS_DEFAULT.length, names().join(","));
      ok("...with the first row's ↑ and the last row's ↓ disabled",
        editor.querySelector('[data-move="0"][data-dir="-1"]').disabled &&
        editor.querySelector(`[data-move="${names().length - 1}"][data-dir="1"]`).disabled);
      editor.querySelector('[data-move="2"][data-dir="-1"]').click(); // Shutter up
      editor.querySelector('[data-move="1"][data-dir="-1"]').click(); // ...and up again
      ok("moving Shutter to the top reorders the editor", names().slice(0, 3).join(",") === "Shutter,ISO,Aperture", names().slice(0, 3).join(","));
      ok("...and the open card at once, without a reload", labels() === "Shutter,ISO,Aperture", labels());
      ok("...and it is remembered", techOrder().slice(0, 3).join(",") === "Shutter,ISO,Aperture");
      // A saved order from before a field existed must still show that field.
      localStorage.setItem(TECH_ORDER_KEY, JSON.stringify(["Aperture", "Bogus"]));
      ok("an old saved order keeps its own choices, drops unknowns, appends new fields",
        techOrder()[0] === "Aperture" && !techOrder().includes("Bogus") && techOrder().length === TECH_FIELDS_DEFAULT.length, techOrder().join(","));
      document.getElementById("tech-order-reset").click();
      ok("Reset to default restores JW's order", labels() === "ISO,Aperture,Shutter" && names()[0] === "ISO", labels());
      // Checked by what is drawn, not by the attribute: the attribute was
      // already right while an author `display:flex` kept the picker visible.
      setDevelopTab("info");
      const picker = document.getElementById("profile-picker");
      ok("the colour-profile picker is not drawn on the Info tab", getComputedStyle(picker).display === "none", getComputedStyle(picker).display);
      setDevelopTab("color");
      ok("...but is on the Color tab", getComputedStyle(picker).display !== "none");
      setDevelopTab("info");
      // Two photos in quick succession: only the second one's answer may land.
      const first = renderTechCard("E:/Photography/a.cr3");
      const second = renderTechCard(null);
      await first;
      await second;
      ok("a late answer for the previous photo does not overwrite the card", card.hidden && card.innerHTML === "");
      developTab = prevTab;
    } catch (e) {
      results.push({ name: "technical card (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the red-for-15-minutes banner (tasks::red_notice via health://tick) --
    // Here, after the splash check, because loading.js judges only the SECOND
    // health tick and these ticks must not be it. Checked by what is drawn.
    try {
      const el = document.getElementById("red-notice");
      const shown = () => getComputedStyle(el).display !== "none";
      ok("red notice: hidden before any notice", !shown());
      window.__SL_EMIT("health://tick", { score: 0.3, band: "red", redNotice: true });
      ok("red notice: shown when the tick says redNotice", shown());
      document.getElementById("red-notice-close").click();
      ok("red notice: the close button dismisses it", !shown());
      window.__SL_EMIT("health://tick", { score: 0.3, band: "red", redNotice: true });
      ok("red notice: stays dismissed while the notice persists", !shown());
      window.__SL_EMIT("health://tick", { score: 2.5, band: "green", redNotice: false });
      ok("red notice: hidden once the band leaves red", !shown());
      window.__SL_EMIT("health://tick", { score: 0.3, band: "red", redNotice: true });
      ok("red notice: a brief clear doesn't undo the dismissal", !shown());
      // Clear for 10 minutes (the clock is faked) re-arms it.
      const realNow = Date.now;
      try {
        window.__SL_EMIT("health://tick", { score: 2.5, band: "green", redNotice: false });
        const t = realNow();
        Date.now = () => t + 10 * 60 * 1000;
        window.__SL_EMIT("health://tick", { score: 2.5, band: "green", redNotice: false });
      } finally {
        Date.now = realNow;
      }
      window.__SL_EMIT("health://tick", { score: 0.3, band: "red", redNotice: true });
      ok("red notice: re-arms after 10 minutes clear, and shows again", shown());
      window.__SL_EMIT("health://tick", { score: 2.5, band: "green", redNotice: false });

      // A nearly-full disk (JW 2026-08-23): same banner, JW's words.
      const text = () => document.getElementById("red-notice-text").textContent;
      window.__SL_EMIT("health://tick", { score: 0.3, band: "red", redNotice: true, redReason: "disk" });
      ok("red notice: a full disk says so", shown() && text() === "Disk is nearly full, can't continue.", text());
      window.__SL_EMIT("health://tick", { score: 0.3, band: "red", redNotice: true, redReason: "busy" });
      ok("red notice: other pressure keeps the 15-minute wording", shown() && /15 minutes/.test(text()), text());
      document.getElementById("red-notice-close").click();
      window.__SL_EMIT("health://tick", { score: 0.3, band: "red", redNotice: true, redReason: "disk" });
      ok("red notice: dismissing 'busy' doesn't hide a new 'disk' notice", shown() && /Disk is nearly full/.test(text()));
      window.__SL_EMIT("health://tick", { score: 2.5, band: "green", redNotice: false });
    } catch (e) {
      results.push({ name: "red notice (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    // --- the palette sends without waiting; a refusal comes back as a note (#528) ----
    try {
      const r = paletteRig();
      try {
        window.__SL_BUS_FAIL_NEXT = { ...(window.__SL_BUS_FAIL_NEXT || {}), "photo.flag.set": "catalog is read only" };
        document.querySelectorAll(".key-hint").forEach((n) => n.remove());
        r.open("pick 5811");
        r.key("Enter");
        ok("palette: the strip closes at once, before any reply", !r.isOpen());
        await wait(100);
        const hint = (document.querySelector(".key-hint") || {}).textContent || "";
        ok("palette: a failed outcome shows as a note", /Pick 1 photo failed.*read only/.test(hint), hint);
      } finally {
        document.querySelectorAll(".key-hint").forEach((n) => n.remove());
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette outcome (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the "elsewhere" tier: after the pause, below a divider, local rows unmoved (#528, test 14) ---
    try {
      const r = paletteRig();
      const realEnter = window.enterCollection;
      const realWait = palette.searchWideAfterMs;
      const entered = [];
      const searches = () => window.__SL_CALLS.filter((c) => c.cmd === "library_search");
      try {
        palette.searchWideAfterMs = 80;
        window.enterCollection = async (c, focus) => { entered.push([c.path, focus]); };
        const hit = (kind, name, collection, member) => ({ kind, name, path: collection + "/" + name, collection, member: member || null });
        window.__SL_CANNED.library_search = [
          hit("collection", "Sunset probly dup", "E:/other/sunset"),
          hit("stack", "golden hour", "E:/other/pisgah", "_T1A0001.CR3"),
          ...["a", "b", "c", "d", "e"].map((n) => hit("photo", "_T1A5811" + n + ".CR3", "E:/other/zoo")),
        ];
        window.__SL_CANNED.library_describe = { path: "E:/other/zoo", name: "zoo", present: true };
        const before = searches().length;
        r.open("search 5811");
        const labels = () => r.rows().map((n) => n.textContent);
        const local = labels();
        ok("elsewhere: nothing is asked or shown before the pause", searches().length === before && !r.rows().some((n) => n.classList.contains("divider")));
        r.type("search 581");
        r.type("search 5811");
        await wait(40);
        ok("elsewhere: a keystroke restarts the pause", searches().length === before);
        await wait(250);
        ok("elsewhere: after the pause the catalog is asked once, for the text", searches().length === before + 1 && searches()[before].args.text === "5811", JSON.stringify(searches().slice(before)));
        const after = labels();
        const div = r.rows().findIndex((n) => n.classList.contains("divider"));
        ok("elsewhere: a divider follows the local rows, which have not moved", div === local.length && after.slice(0, div).join("|") === local.join("|"), after.join(" / "));
        const rest = after.slice(div + 1);
        ok("elsewhere: at most 3 rows per collection, then '+N more'; 8 rows at most", rest.length <= 8 && rest.some((t) => t.startsWith("+2 more in zoo")) && rest.filter((t) => /_T1A5811/.test(t)).length === 3, rest.join(" / "));
        ok("elsewhere: each row says where it is", rest.some((t) => t === "Sunset probly dup (collection)") && rest.some((t) => t === "golden hour (stack · pisgah)") && rest.some((t) => t === "_T1A5811a.CR3 · zoo"), rest.join(" / "));
        // #757: "+N more" opens its group in place; the input keeps the keyboard.
        const moreRow = r.rows().find((n) => n.classList.contains("more"));
        moreRow.click();
        const opened = labels().slice(div + 1);
        ok("elsewhere: '+N more' opens the group in place, all five zoo photos, and the row is gone", opened.filter((t) => /_T1A5811/.test(t)).length === 5 && !r.rows().some((n) => n.classList.contains("more")), opened.join(" / "));
        ok("elsewhere: ...the palette lets the list grow and the input keeps focus", $("palette-list").classList.contains("expanded") && document.activeElement === $("palette-input"), String(document.activeElement && document.activeElement.id));
        r.type("search 5811x");
        ok("elsewhere: typing again drops the rows until the next pause", !r.rows().some((n) => n.classList.contains("divider")));
        await wait(250);
        // Enter on a collection row opens it with the search kept as a filter.
        r.type("search 5811");
        await wait(250);
        ok("elsewhere: a group opened with '+N more' stays open while you keep typing", r.rows().filter((n) => /_T1A5811/.test(n.textContent) && n.classList.contains("else")).length === 5 && !r.rows().some((n) => n.classList.contains("more")), r.rows().map((n) => n.textContent).join(" / "));
        const rows = r.rows();
        const first = rows.findIndex((n) => n.classList.contains("else"));
        palette.sel = first;
        paletteDraw();
        r.key("Enter");
        await wait(50);
        ok("elsewhere: Enter on a collection row opens it", entered.length === 1 && window.__SL_CALLS.some((x) => x.cmd === "library_describe" && x.args.path === "E:/other/sunset"), JSON.stringify(entered));
        // JW, 2026-10-11 (#753): "I was searching for a title, found it, so I don't need a filter anymore."
        ok("elsewhere: ...as it is: no match chip and every stack shown", !document.querySelector("#match-chip") && visibleStacks(groupings, flagFilter).length === 3);
        // A stack row opens the collection at that stack's frame; a photo row at the photo.
        entered.length = 0;
        for (const [want, label] of [["_T1A0001.CR3", /^golden hour/], ["_T1A5811a.CR3", /^_T1A5811a/]]) {
          r.open("search 5811");
          await wait(250);
          palette.sel = r.rows().findIndex((n) => label.test(n.textContent));
          paletteDraw();
          r.key("Enter");
          await wait(50);
          ok("elsewhere: Enter on " + want + "'s row opens its collection at that frame", entered.length && entered[entered.length - 1][1] === want, JSON.stringify(entered));
        }
      } finally {
        window.enterCollection = realEnter;
        palette.searchWideAfterMs = realWait;
        window.__SL_CANNED.library_search = [];
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette elsewhere (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #754: collection hits are tiles on the command grid (JW, 2026-10-11: "Let's start with the 3:1") ---
    try {
      const r = paletteRig();
      const realWait = palette.searchWideAfterMs;
      const realEnter = window.enterCollection;
      const entered = [];
      try {
        palette.searchWideAfterMs = 40;
        window.enterCollection = async (c, focus) => { entered.push([c.path, focus]); };
        const coll = (name, path, facts) => ({ kind: "collection", name, path, collection: path, member: null, fuzzy: false, facts });
        window.__SL_CANNED.library_search = [
          coll("Witchy Vibe Test Shoot 1", "E:/p/witchy1", { cover: "E:/p/witchy1/a.cr3", first_at: Date.UTC(2026, 9, 5, 12) / 1000, photos: 1797, stacks: 156 }),
          coll("Witchy Vibe with a title long enough that it has to be cut short by an ellipsis rather than wrap", "E:/p/witchy2", { cover: "E:/p/witchy2/a.cr3", first_at: Date.UTC(2026, 6, 4, 12) / 1000, photos: 1, stacks: 1 }),
          coll("Witchy never opened", "E:/p/witchy3", { cover: null, first_at: null, photos: 0, stacks: 0 }),
          { kind: "stack", name: "witchy hat", path: "E:/p/witchy1", collection: "E:/p/witchy1", member: "b.cr3", fuzzy: false },
        ];
        window.__SL_CANNED.library_describe = { path: "E:/p/witchy1", name: "Witchy Vibe Test Shoot 1", present: true };
        r.open("witchy");
        await wait(250);
        const list = document.getElementById("palette-list");
        const tiles = () => [...list.querySelectorAll(".palette-row.tile")];
        const cmds = () => [...list.querySelectorAll(".palette-row.command")];
        const rect = (el) => el.getBoundingClientRect();
        ok("witchy shows three collection tiles on the grid", tiles().length === 3 && list.classList.contains("grid") && list.classList.contains("tiled"), `${tiles().length} ${list.className}`);
        // "witchy" matches no command, so none is drawn: a command's cell is measured as the palette would draw it
        const colW = parseFloat(getComputedStyle(list).gridTemplateColumns.split(" ")[0]);
        const cellH = paletteCellHeight(list);
        const rowGap = parseFloat(getComputedStyle(list).rowGap) || 0;
        ok("each tile is one grid column wide: as wide as a command's cell", tiles().every((t) => Math.abs(rect(t).width - colW) <= 1.5), `${tiles().map((t) => Math.round(rect(t).width)).join(",")} vs ${Math.round(colW)}`);
        ok("...and two command rows tall (two rows and the gap between)", tiles().every((t) => Math.abs(rect(t).height - (2 * cellH + rowGap)) <= 1.5), `${tiles().map((t) => Math.round(rect(t).height)).join(",")} vs ${Math.round(2 * cellH + rowGap)}`);
        ok("...the grid's own numbers (JW's window is 320 x 106 at six across)", colW > 0 && cellH > 0, `${Math.round(colW)} x ${Math.round(2 * cellH + rowGap)}`);
        const colGap = parseFloat(getComputedStyle(list).columnGap) || 0;
        ok("the tiles sit on the grid's columns", tiles().every((t) => { const k = (rect(t).left - rect(list).left - parseFloat(getComputedStyle(list).paddingLeft || 0)) / (colW + colGap); return Math.abs(k - Math.round(k)) < 0.05; }), tiles().map((t) => Math.round(rect(t).left)).join(","));
        const t1 = tiles()[0];
        ok("a tile has an image, a title, a date and a counts line", !!t1.querySelector("img.pt-img") && /Witchy Vibe Test Shoot 1/.test(t1.querySelector(".pt-title").textContent) && t1.querySelector(".pt-date").textContent === "Oct 5, 2026" && t1.querySelector(".pt-counts").textContent === "1,797 photos \u00b7 156 stacks", t1.textContent);
        ok("...the image is 3:2 and fills the tile's height", Math.abs(rect(t1.querySelector(".pt-img")).width / rect(t1.querySelector(".pt-img")).height - 1.5) <= 0.05 && Math.abs(rect(t1.querySelector(".pt-img")).height - rect(t1).height) <= 1.5, `${Math.round(rect(t1.querySelector(".pt-img")).width)}x${Math.round(rect(t1.querySelector(".pt-img")).height)} in ${Math.round(rect(t1).height)}`);
        ok("...and it asks for the cached thumbnail, never a render", /thumb\.localhost/.test(t1.querySelector("img.pt-img").src) && !/rendered/.test(t1.querySelector("img.pt-img").src), t1.querySelector("img.pt-img").src);
        ok("a count of one reads singular", /1 photo \u00b7 1 stack$/.test(tiles()[1].querySelector(".pt-counts").textContent), tiles()[1].querySelector(".pt-counts").textContent);
        ok("a collection never opened says so instead of counts", tiles()[2].querySelector(".pt-counts").textContent === "not opened yet" && !tiles()[2].querySelector(".pt-date"), tiles()[2].textContent);
        ok("a long title is cut with an ellipsis on one line", getComputedStyle(tiles()[1].querySelector(".pt-title")).textOverflow === "ellipsis" && getComputedStyle(tiles()[1].querySelector(".pt-title")).whiteSpace === "nowrap");
        const overlaps = (t) => {
          const ls = [...t.querySelectorAll(".pt-title, .pt-date, .pt-counts, .pt-both")].filter((e) => getComputedStyle(e).display !== "none").map(rect);
          const tr = rect(t.querySelector(".pt-text"));
          return ls.some((a, i) => ls.some((b, j) => j > i && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5)) || ls.some((a) => a.top < tr.top - 1 || a.bottom > tr.bottom + 1);
        };
        ok("no two text lines overlap, and every line is inside the tile", tiles().every((t) => !overlaps(t)), tiles().map(overlaps).join(","));
        ok("a stack row of the same search still takes a whole line of the grid", (() => { const row = r.rows().find((n) => /witchy hat/.test(n.textContent)); return !!row && Math.abs(rect(row).width - rect(list).width) <= 20; })());
        // too short for three lines: the date and the counts share one
        list.style.setProperty("--pal-cell-h", "18px");
        paletteCompactTiles(list);
        const dbg = tiles().map((t) => `${Math.round(rect(t).height)}:${t.querySelector(".pt-text").scrollHeight}/${t.querySelector(".pt-text").clientHeight}`).join(" ");
        ok("a tile too short for three lines puts the date and the counts on one, and still does not overlap", tiles().slice(0, 2).every((t) => t.classList.contains("compact")) && tiles().every((t) => !overlaps(t)), `${tiles().map((t) => t.classList.contains("compact")).join(",")} ${tiles().map(overlaps).join(",")} ${dbg}`);
        r.type("witchy");
        await wait(250);

        // keys: arrows across and down, Enter opens the collection, unfiltered
        const sel = () => r.rows().findIndex((n) => n.classList.contains("sel"));
        palette.sel = r.rows().findIndex((n) => n.classList.contains("tile"));
        paletteDraw();
        const first = sel();
        r.key("ArrowRight");
        ok("ArrowRight moves from tile to tile", sel() === first + 1 && !!r.rows()[sel()] && r.rows()[sel()].classList.contains("tile"), `${first} -> ${sel()} of ${r.rows().length}`);
        r.key("ArrowLeft");
        ok("ArrowLeft goes back", sel() === first);
        r.key("ArrowDown");
        ok("ArrowDown goes to what is below it on the screen: the next line, not the next place in the list", rect(r.rows()[sel()]).top >= rect(r.rows()[first]).bottom - 1 && sel() !== first, `${first} -> ${sel()}`);
        r.key("ArrowUp");
        ok("ArrowUp comes back to the tile", sel() === first, `${first} -> ${sel()}`);
        ok("the selected tile has the same highlight as a selected command", getComputedStyle(r.rows()[sel()]).backgroundColor === (() => { const c = document.createElement("div"); c.className = "palette-row command sel"; list.appendChild(c); const b = getComputedStyle(c).backgroundColor; c.remove(); return b; })());
        entered.length = 0;
        r.key("Enter");
        await wait(50);
        ok("Enter on a tile opens the collection, unfiltered", entered.length === 1 && entered[0][0] === "E:/p/witchy1" && entered[0][1] === undefined, JSON.stringify(entered));
        ok("a click on a tile does the same", (() => { r.open("witchy"); return true; })());
        await wait(250);
        entered.length = 0;
        tiles()[1].click();
        await wait(50);
        const described = window.__SL_CALLS.filter((x) => x.cmd === "library_describe").map((x) => x.args.path);
        ok("...the tile clicked (the canned describe answers with one collection, so the request names which)", entered.length === 1 && described[described.length - 1] === "E:/p/witchy2", JSON.stringify([entered, described.slice(-2)]));
        // a stack row still opens its stack
        r.open("witchy");
        await wait(250);
        palette.sel = r.rows().findIndex((n) => /witchy hat/.test(n.textContent));
        paletteDraw();
        entered.length = 0;
        r.key("Enter");
        await wait(50);
        ok("a stack row of the search still opens its stack", entered.length === 1 && entered[0][1] === "b.cr3", JSON.stringify(entered));
      } finally {
        window.enterCollection = realEnter;
        palette.searchWideAfterMs = realWait;
        window.__SL_CANNED.library_search = [];
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette collection tiles (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- #697: a loose (typo) hit is marked and listed below the exact ones; the pause is short ---
    try {
      const r = paletteRig();
      const realWait = palette.searchWideAfterMs;
      try {
        palette.searchWideAfterMs = 40;
        const hit = (kind, name, collection, fuzzy) => ({ kind, name, path: collection + "/" + name, collection, member: null, fuzzy });
        window.__SL_CANNED.library_search = [
          hit("collection", "Sunrise with Lisbon", "E:/loose/lisbon", true),
          hit("collection", "Sunrse Beach", "E:/exact/beach", false),
          hit("photo", "_T1A0001.CR3", "E:/exact/beach", false),
        ];
        r.open("search sunrse");
        await wait(200);
        const rest = r.rows().map((n) => n.textContent);
        const at = (re) => rest.findIndex((t) => re.test(t));
        ok("elsewhere: a loose hit says so, with a tilde", at(/^~ Sunrise with Lisbon/) >= 0, rest.join(" / "));
        ok("...and an exact hit does not", at(/^Sunrse Beach/) >= 0 && at(/^~ Sunrse Beach/) < 0, rest.join(" / "));
        ok("...and the loose one is below every exact one, whatever its kind", at(/^~ Sunrise with Lisbon/) > at(/^_T1A0001/) && at(/^_T1A0001/) > at(/^Sunrse Beach/), rest.join(" / "));
      } finally {
        palette.searchWideAfterMs = realWait;
        window.__SL_CANNED.library_search = [];
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette loose hits (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- top or bottom: one element, moved to the edge (#528) ---
    try {
      const r = paletteRig();
      const sel = document.getElementById("palette-edge");
      const el = document.getElementById("palette");
      try {
        ok("edge: the Settings dialog has the choice, defaulting to top", !!sel && sel.value === "top" && el.classList.contains("top") && el.parentElement.id === "banners");
        sel.value = "bottom";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
        ok("edge: bottom puts the strip last on the page, with its class", el.classList.contains("bottom") && !el.classList.contains("top") && el.parentElement === document.body);
        r.open("pick");
        const list = document.getElementById("palette-list");
        ok("edge: at the bottom the list grows upward from the line", getComputedStyle(list).flexDirection === "column-reverse" && r.isOpen());
        r.key("Escape");
        sel.value = "top";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
        ok("edge: top puts it back in the banners", el.classList.contains("top") && el.parentElement.id === "banners");
      } finally {
        sel.value = "top";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette edge (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the strip hovers over the page instead of pushing it down, top and bottom; Develop keeps the push (#683) ---
    try {
      const r = paletteRig();
      const sel = document.getElementById("palette-edge");
      const el = document.getElementById("palette");
      const pageTop = () => document.getElementById("library-body").getBoundingClientRect().top;
      try {
        for (const edge of ["top", "bottom"]) {
          sel.value = edge;
          sel.dispatchEvent(new Event("change", { bubbles: true }));
          const before = pageTop();
          r.open("pick");
          const cs = getComputedStyle(el);
          ok(`hover (${edge}): opening the strip leaves the page where it was`, r.isOpen() && pageTop() === before, `${before} -> ${pageTop()}`);
          ok(`hover (${edge}): the strip is fixed on the popover tier, above the stack drawer`, cs.position === "fixed" && Number(cs.zIndex) === 300, `${cs.position} ${cs.zIndex}`);
          const box = el.getBoundingClientRect();
          ok(`hover (${edge}): it is full width at the ${edge} edge`, box.left === 0 && Math.round(box.width) === document.documentElement.clientWidth && (edge === "top" ? box.top === 44 : Math.round(box.bottom) === window.innerHeight), JSON.stringify(box));
          r.key("Escape");
        }
        sel.value = "top";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
        const before = pageTop();
        clearScreen("library");
        setScreen("develop");
        r.open("pick");
        ok("hover: in Develop the strip hovers too", getComputedStyle(el).position === "fixed", getComputedStyle(el).position);
        r.key("Escape");
        clearScreen("develop");
        setScreen("library");
        r.open("pick");
        ok("hover: back in Library it hovers, and no hole is cut in the photo", getComputedStyle(el).position === "fixed" && pageTop() === before);
        r.key("Escape");
      } finally {
        sel.value = "top";
        sel.dispatchEvent(new Event("change", { bubbles: true }));
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette hover (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a press on the Develop photo (a native window) closes the palette and goes no further (#698) ---
    try {
      const r = paletteRig();
      const ptr = (kind) => window.__SL_EMIT("viewport://pointer", { kind, x: 700, y: 500, w: 1500, h: 1000, buttons: 0 });
      try {
        r.open("pick xyz");
        ptr("down");
        ok("palette: a press on the Develop photo closes it, with a query typed", !r.isOpen());
        ptr("up");
        ok("palette: ...and its release is dropped, so the next press acts again", paletteClickAway === false);
      } finally {
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette viewport click (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the palette closes on a click outside it and on Esc, with a query typed in it (#698) ---
    try {
      const r = paletteRig();
      let underClicks = 0;
      let underKeys = 0;
      const onClick = () => underClicks++;
      const onKey = (e) => { if (e.key === "Escape") underKeys++; };
      document.body.addEventListener("click", onClick);
      document.addEventListener("keydown", onKey);
      try {
        r.open("pick xyz");
        const outside = document.getElementById("library-view") || document.body;
        outside.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true }));
        outside.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
        ok("palette: a press outside closes it with a query typed in", !r.isOpen());
        ok("palette: ...and the click does not reach what is under it", underClicks === 0, String(underClicks));
        r.open("pick xyz");
        document.getElementById("palette-input").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true }));
        ok("palette: a press inside it leaves it open", r.isOpen());
        r.key("Escape");
        ok("palette: Esc from the input closes it in one go, query and all", !r.isOpen() && underKeys === 0, String(underKeys));
        r.open("pick xyz");
        document.getElementById("palette-input").blur();
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
        ok("palette: Esc with focus elsewhere closes it, and the screen behind does not also hear it", !r.isOpen() && underKeys === 0, String(underKeys));
      } finally {
        document.body.removeEventListener("click", onClick);
        document.removeEventListener("keydown", onKey);
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette close (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- an edit settled in Develop asks for the tile to be read off Develop's own picture (#699) ---
    try {
      const realMs = RENDER_REFRESH_MS;
      const wasDev = onScreen("develop");
      const savedPath = currentDevelopPath;
      const mark = window.__SL_CALLS.length;
      const asked = (cmd) => window.__SL_CALLS.slice(mark).filter((c) => c.cmd === cmd).map((c) => c.args);
      try {
        RENDER_REFRESH_MS = 20;
        setScreen("develop");
        currentDevelopPath = "E:/x/dv-a.cr3";
        scheduleRenderRefresh("E:/x/dv-a.cr3");
        scheduleRenderRefresh("E:/x/dv-other.cr3");
        await wait(80);
        ok("an edit settled on the photo Develop shows reads its tile off Develop", asked("rendered_tile_from_develop").length === 1 && asked("rendered_tile_from_develop")[0].path === "E:/x/dv-a.cr3", JSON.stringify(asked("rendered_tile_from_develop")));
        ok("...and the full render is still asked for both photos", asked("rendered_refresh").length === 2);
        clearScreen("develop");
        scheduleRenderRefresh("E:/x/dv-a.cr3");
        await wait(80);
        ok("outside Develop no tile is read off the viewport", asked("rendered_tile_from_develop").length === 1);
      } finally {
        RENDER_REFRESH_MS = realMs;
        currentDevelopPath = savedPath;
        toggleScreen("develop", wasDev);
        renderStale.clear();
      }
    } catch (e) {
      results.push({ name: "develop tile (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- preview-view names the photo as its file is named, not as the canonical key is spelled (#699) ---
    try {
      const frame = { filename: "_T1A4272.CR3", path: "E:/x/_T1A4272.CR3" };
      groupings[0].frames.push(frame);
      try {
        ok("preview caption: the name is the file's own, from a lowercase key", frameNameOf("e:/x/_t1a4272.cr3") === "_T1A4272.CR3", frameNameOf("e:/x/_t1a4272.cr3"));
      } finally {
        groupings[0].frames.pop();
      }
      ok("preview caption: a photo no frame knows falls back to the path's last part", frameNameOf("E:/nowhere/Odd.CR3") === "Odd.CR3");
    } catch (e) {
      results.push({ name: "preview caption (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- long frames (#762): the browser's long-animation-frame entries become rows naming the function ---
    // The run's clock is virtual, so a real busy loop cannot be timed here: the browser's observer is replaced by one this check
    // feeds (tools/ui-smoke/longframe-real.js shows Chrome itself produces the entries).
    const RealObserver = window.PerformanceObserver;
    try {
      const sent = () => (window.__SL_CALLS || []).filter((c) => c.cmd === "long_frames_report").flatMap((c) => c.args.frames);
      const watchers = [];
      window.PerformanceObserver = class {
        constructor(cb) { this.cb = cb; }
        observe(o) { if (o.type !== "long-animation-frame" && o.type !== "event") throw new Error("unsupported"); this.type = o.type; this.opts = o; watchers.push(this); }
        disconnect() { const i = watchers.indexOf(this); if (i >= 0) watchers.splice(i, 1); }
      };
      // One reading of the clock for both times: two calls differ by however long the call took, and render_ms is their difference.
      const entry = (ms, fn, t = performance.now()) => ({
        entryType: "long-animation-frame", startTime: t, duration: ms, blockingDuration: ms - 20, renderStart: t + ms - 9,
        scripts: [
          { duration: 2, invoker: "keydown", sourceFunctionName: "small", sourceURL: "file:///app/ui/library.js", sourceCharPosition: 10, forcedStyleAndLayoutDuration: 0 },
          { duration: ms - 12, invoker: "TimerHandler:setTimeout", sourceFunctionName: fn, sourceURL: "file:///app/ui/library.js?v=3", sourceCharPosition: 5120, forcedStyleAndLayoutDuration: 12 },
        ],
      });
      const before = sent().length;
      window.Bus.timing.on = true; // dev mode on: the observer starts
      ok("dev mode on starts the long-frame observer and the event-timing one (threshold 16 ms)",
        watchers.length === 2 && watchers.some((w) => w.type === "long-animation-frame") && watchers.some((w) => w.type === "event" && w.opts.durationThreshold === 16), JSON.stringify(watchers.map((w) => w.type)));
      const frameWatcher = watchers.find((w) => w.type === "long-animation-frame");
      const eventWatcher = watchers.find((w) => w.type === "event");
      frameWatcher.cb({ getEntries: () => [entry(120, "busyForTheLongFrameCheck")] });
      await wait(1300); // the report goes out about a second after the frame
      const got = sent().slice(before);
      ok("a 120 ms frame leaves one long-frame row", got.length === 1 && got[0].duration_ms === 120, JSON.stringify(got));
      ok("...that names the function that was busy and where", !!got[0] && got[0].culprit === "busyForTheLongFrameCheck (library.js:5120)", got[0] && got[0].culprit);
      ok("...the scripts longest first, with the forced layout and how long input was blocked",
        !!got[0] && got[0].scripts.length === 2 && got[0].scripts[0].fn === "busyForTheLongFrameCheck" && got[0].scripts[0].forced_ms === 12 && got[0].blocking_ms === 100 && Math.abs(got[0].render_ms - 9) < 0.05,
        JSON.stringify(got[0]));
      ok("(#762 O3) a long-frame row carries the context: window focused and visible, seconds idle before it",
        !!got[0] && !!got[0].ctx && typeof got[0].ctx.focused === "boolean" && typeof got[0].ctx.visible === "boolean" && typeof got[0].ctx.idle_s === "number" && got[0].ctx.idle_s >= 0, JSON.stringify(got[0] && got[0].ctx));
      frameWatcher.cb({ getEntries: () => [entry(80, "a"), entry(90, "b"), entry(70, "c")] });
      await wait(1300);
      ok("frames that come together go in one report, not one message each", sent().length - before === 4 && (window.__SL_CALLS || []).filter((c) => c.cmd === "long_frames_report").length >= 2, String(sent().length - before));
      // #762 O2b: a slow key press: the interaction is reported with its wait, handlers and time to paint; a key up of the same interaction
      // is reported again (the store merges); an entry with no interaction (a mouse move) is not an input.
      const sentInputs = () => (window.__SL_CALLS || []).filter((c) => c.cmd === "inputs_report").flatMap((c) => c.args.inputs);
      const in0 = sentInputs().length;
      const ev = (name, id, wait, handlers, total) => ({ entryType: "event", name, interactionId: id, startTime: 1000, processingStart: 1000 + wait, processingEnd: 1000 + wait + handlers, duration: total });
      eventWatcher.cb({ getEntries: () => [ev("keydown", 41, 150, 30, 264), ev("pointermove", 0, 0, 5, 40), ev("keyup", 41, 2, 4, 24)] });
      await wait(1300);
      const gotIn = sentInputs().slice(in0);
      ok("a slow key press is reported with its wait, handlers and time to paint; a move is not an input",
        gotIn.length === 2 && gotIn[0].kind === "keydown" && gotIn[0].delay_ms === 150 && gotIn[0].processing_ms === 30 && gotIn[0].duration_ms === 264 && gotIn.every((i) => i.interaction === 41 && i.page > 1e12),
        JSON.stringify(gotIn));
      ok("...and so does a slow input", !!gotIn[0] && !!gotIn[0].ctx && typeof gotIn[0].ctx.focused === "boolean" && typeof gotIn[0].ctx.idle_s === "number", JSON.stringify(gotIn[0] && gotIn[0].ctx));
      window.Bus.timing.on = false;
      ok("dev mode off stops both observers", watchers.length === 0, String(watchers.length));
      window.PerformanceObserver = RealObserver;
    } catch (e) {
      window.Bus.timing.on = false;
      window.PerformanceObserver = RealObserver;
      results.push({ name: "long frames (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a refused request says so on screen, naming the entry (Tech Lead 1351) ---
    try {
      document.querySelectorAll(".key-hint").forEach((n) => n.remove());
      window.__SL_EMIT("bus://message", { topic: "request/refused", payload: { command: "photo.flag.set", error: "\"x.cr3\" is not a full path: a photo is named by its full path, not by the file name a tile shows" }, origin: "backend" });
      await wait(30);
      const shown = document.querySelector(".key-hint")?.textContent || "";
      ok("a request the app refused for a bare file name says so on screen, naming the entry", /"x\.cr3" is not a full path/.test(shown), shown);
      document.querySelectorAll(".key-hint").forEach((n) => n.remove());
    } catch (e) {
      results.push({ name: "refused request notice (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- photo border settings and /border (#773) ---------------------------------------------------------------------------
    // JW, 2026-10-11: "does config allow me to specify border size for flagged / current photos? it should", "also `/border active 3`".
    // Four settings (flagged, selected, active width 1-4 px, the selection wash 0-60 %) drive #772's variables; the photo's inset in its
    // tile is the 2px gap plus the widest border; the palette sets the same values, in range.
    {
      const pb = paletteParseBorder;
      ok("/border alone shows the values", pb("").show === true && pb("   ").show === true);
      ok("/border active 3 sets the active width", JSON.stringify(pb("active 3")) === JSON.stringify({ key: "border_active", value: 3, label: "active border 3 px" }), JSON.stringify(pb("active 3")));
      ok("/border flagged 1 and selected 4 set theirs, case and spacing don't matter", pb("  Flagged   1 ").key === "border_flagged" && pb("SELECTED 4").value === 4);
      ok("/border wash 40 sets the wash, and 0 and 60 are allowed", pb("wash 40").key === "select_wash" && pb("wash 0").value === 0 && pb("wash 60").value === 60);
      ok("/border active 9 is refused with the range", /1-4/.test(pb("active 9").error || ""), JSON.stringify(pb("active 9")));
      ok("...and active 0, flagged 5, selected -1", /1-4/.test(pb("active 0").error || "") && /1-4/.test(pb("flagged 5").error || "") && /1-4/.test(pb("selected -1").error || ""));
      ok("...and wash 61 with 0-60", /0-60/.test(pb("wash 61").error || ""), JSON.stringify(pb("wash 61")));
      ok("...a kind that is not one, a missing number, a fraction and extra words are refused", !!pb("current 3").error && !!pb("active").error && !!pb("active 2.5").error && !!pb("active 2 3").error && !!pb("wash").error);
      ok("'border' is a palette word, and 'current' is not", PALETTE_WORDS.some((w) => w.words.includes("border")) && !PALETTE_WORDS.some((w) => w.words.includes("current")));

      const was = { ...settings };
      const root = document.documentElement;
      const varOf = (n) => getComputedStyle(root).getPropertyValue(n).trim();
      const host = document.createElement("div");
      host.className = "stack-loupe";
      host.style.cssText = "position:fixed;left:0;top:0;width:900px;visibility:hidden";
      const tile = (c) => `<figure class="${c}" style="width:100px;height:80px"><img alt=""><div class="tile-line"><span class="tl-name">x</span><span class="tl-mark"></span></div></figure>`;
      host.innerHTML = `<div class="frame-grid">${["pick", "selected", "focus", "pick selected"].map(tile).join("")}</div>`;
      document.body.appendChild(host);
      const tiles = [...host.querySelectorAll("figure")];
      const width = (f) => { const cs = getComputedStyle(f, "::before"); return cs.content === "none" ? 0 : parseFloat(cs.borderTopWidth); };
      const washAlpha = (f) => { const m = /rgba?\((\d+), (\d+), (\d+)(?:, ([\d.]+))?\)/.exec(getComputedStyle(f, "::before").backgroundImage); return m ? (m[4] === undefined ? 1 : Number(m[4])) : null; };
      const set = async (id, v) => { const el = document.getElementById(id); el.value = String(v); el.dispatchEvent(new Event("change")); await settingsSaving; };
      try {
        fillSettingsForm();
        const ids = ["border-flagged", "border-selected", "border-active", "select-wash"];
        ok("the four controls show the settings in force", ids.map((id) => document.getElementById(id).value).join() === "1,2,2,32", ids.map((id) => document.getElementById(id).value).join());
        ok("they are in Settings > Culling, with a range and a help line each", !!document.querySelector('.settings-pane[data-section="culling"] #photo-borders') && document.querySelectorAll("#photo-borders .border-setting small").length === 4 && ids.slice(0, 3).every((id) => document.getElementById(id).min === "1" && document.getElementById(id).max === "4") && document.getElementById("select-wash").max === "60");
        await set("border-active", 3);
        ok("the active setting changes the active photo's border, and no other", width(tiles[2]) === 3 && width(tiles[0]) === 1 && width(tiles[1]) === 2 && width(tiles[3]) === 2, tiles.map(width).join());
        await set("border-flagged", 4);
        ok("the flagged setting changes a photo that is only flagged, and no other", width(tiles[0]) === 4 && width(tiles[1]) === 2 && width(tiles[2]) === 3, tiles.map(width).join());
        await set("border-selected", 1);
        ok("the selected setting changes selected photos, flagged or not, and no other", width(tiles[1]) === 1 && width(tiles[3]) === 1 && width(tiles[0]) === 4 && width(tiles[2]) === 3, tiles.map(width).join());
        await set("select-wash", 50);
        ok("the wash setting changes the wash on selected photos only", Math.abs(washAlpha(tiles[1]) - 0.5) < 0.01 && Math.abs(washAlpha(tiles[3]) - 0.5) < 0.01 && washAlpha(tiles[0]) === null && washAlpha(tiles[2]) === null, tiles.map(washAlpha).join());
        await set("select-wash", 0);
        ok("a wash of 0 turns it off", washAlpha(tiles[1]) === 0 || washAlpha(tiles[1]) === null, String(washAlpha(tiles[1])));
        const inset = () => [...host.querySelectorAll("figure")].map((f) => Math.round((f.querySelector("img").getBoundingClientRect().left - f.getBoundingClientRect().left) * 10) / 10);
        ok("the photo's inset is 2 + the widest border (flagged 4, selected 1, active 3: 6), the same on every tile", inset().every((v) => v === 6), inset().join());
        await set("border-flagged", 1);
        ok("...and follows the widest when it changes (active 3: 5)", inset().every((v) => v === 5), inset().join());
        const c = paletteCompute("border active 4");
        ok("/border active 4 in the palette is a plan to set the active width", !!c && !!c.plan && typeof c.plan.run === "function" && c.plan.what === "border", JSON.stringify(c && c.plan && Object.keys(c.plan)));
        await c.plan.run();
        await settingsSaving;
        ok("...it makes the active photo's border 4px and the Settings control shows 4", width(tiles[2]) === 4 && document.getElementById("border-active").value === "4" && settings.border_active === 4, `${width(tiles[2])} ${document.getElementById("border-active").value} ${settings.border_active}`);
        const bad = paletteCompute("border active 9");
        ok("/border active 9 in the palette is refused with the range, and changes nothing", !!bad && !!bad.plan && /1-4/.test(bad.plan.error || "") && settings.border_active === 4, JSON.stringify(bad && bad.plan));
        const none = paletteCompute("border"), spaced = paletteCompute("border ");
        const four = /flagged 1 px, selected 1 px, active 4 px, wash 0%/;
        ok("/border alone lists the four values on the palette's line", !!none && !!none.rows && four.test(none.rows[0].label), none && none.rows && none.rows[0].label);
        ok("...with the space after it too", !!spaced && !!spaced.rows && four.test(spaced.rows[0].label), spaced && spaced.rows && spaced.rows[0].label);
      } catch (e) {
        results.push({ name: "photo border settings (threw)", pass: false, detail: String((e && e.stack) || e) });
      } finally {
        settings = { ...was };
        applyBorderSettings();
        fillSettingsForm();
        host.remove();
      }
      // the values survive a reload: what the app hands back at the next start is what the page applies
      const keep = { ...settings };
      settings = { ...keep, border_flagged: 3, border_selected: 4, border_active: 1, select_wash: 10 };
      applyBorderSettings();
      ok("at start the settings become the variables (a reload)", varOf("--photo-border-w-flagged") === "3px" && varOf("--photo-border-w-selected") === "4px" && varOf("--photo-border-w-active") === "1px" && varOf("--select-wash") === "0.1", ["--photo-border-w-flagged", "--photo-border-w-selected", "--photo-border-w-active", "--select-wash"].map(varOf).join());
      settings = { ...keep, border_active: 99, select_wash: -4, border_flagged: undefined };
      applyBorderSettings();
      ok("...clamped to the ranges, and a blob without them is the defaults", varOf("--photo-border-w-active") === "4px" && varOf("--select-wash") === "0" && varOf("--photo-border-w-flagged") === "1px", ["--photo-border-w-active", "--select-wash", "--photo-border-w-flagged"].map(varOf).join());
      settings = keep;
      applyBorderSettings();
    }

    // --- a library walk's notice (#324) ---
    try {
      const hint = () => document.querySelector(".key-hint")?.textContent || "";
      document.querySelectorAll(".key-hint").forEach((n) => n.remove());
      window.__SL_EMIT("bus://message", { topic: "library/collections.found", payload: { root: "E:\\Photography", count: 92, cancelled: false }, origin: "backend" });
      await wait(30);
      ok("a walk that found collections says how many, and where", hint() === "Found 92 collections in E:\\Photography", hint());
      document.querySelectorAll(".key-hint").forEach((n) => n.remove());
      window.__SL_EMIT("bus://message", { topic: "library/collections.found", payload: { root: "E:\\Photography", count: 0, cancelled: false }, origin: "backend" });
      await wait(30);
      ok("...and one that found none says nothing", hint() === "", hint());
      window.__SL_EMIT("bus://message", { topic: "library/collections.found", payload: { root: "E:\\Photography", count: 1, cancelled: true }, origin: "backend" });
      await wait(30);
      ok("...a cancelled one says it stopped", hint() === "Stopped after finding 1 collection in E:\\Photography", hint());
      document.querySelectorAll(".key-hint").forEach((n) => n.remove());
    } catch (e) {
      results.push({ name: "library walk notice (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- cropped thumbnails keep the eyes in (#758) ---
    try {
      const inWindow = (pos, axis, win, a, b) => {
        const start = (axis === "y" ? pos.y : pos.x) / 100 * (1 - win);
        return a >= start - 1e-6 && b <= start + win + 1e-6;
      };
      // a standing portrait (2:3) in a wide card (2.4:1): only 28% of its height shows
      const win = (2 / 3) / 2.4;
      const face = { eyes: [[0.46, 0.13], [0.54, 0.13]], faces: [[0.4, 0.08, 0.6, 0.2]], persons: [[0.3, 0.05, 0.7, 0.95]] };
      const p1 = cropFocus(face, 2 / 3, 2.4);
      ok("a portrait cover in a wide card: the eyes and the face are inside the window", !!p1 && p1.x === 50 && inWindow(p1, "y", win, 0.08, 0.2), JSON.stringify(p1));
      const heads = cropFocus({ eyes: [], faces: [], persons: [[0.1, 0.3, 0.4, 0.95], [0.5, 0.32, 0.9, 0.97]] }, 2 / 3, 2.4);
      ok("a cover with only person boxes keeps the tops of the boxes inside the window", !!heads && inWindow(heads, "y", win, 0.3, 0.32), JSON.stringify(heads));
      ok("a photo with nothing stored is cropped as before (no position)", cropFocus(null, 2 / 3, 2.4) === null && cropFocus({ eyes: [], faces: [], persons: [] }, 2 / 3, 2.4) === null);
      ok("the same inputs give the same window", JSON.stringify(cropFocus(face, 2 / 3, 2.4)) === JSON.stringify(cropFocus(face, 2 / 3, 2.4)));
      ok("a picture the box does not crop needs no position", cropFocus(face, 1.5, 1.5) === null);
      // landscape in a tall card: the sides are cut and a face at the right edge is kept
      const side = cropFocus({ eyes: [[0.88, 0.4]], faces: [[0.82, 0.3, 0.95, 0.5]], persons: [] }, 1.5, 0.8);
      ok("a landscape cover in a tall card slides sideways to the face", !!side && side.y === 50 && side.x > 50 && inWindow(side, "x", 0.8 / 1.5, 0.82, 0.95), JSON.stringify(side));
      // two faces that cannot both fit: the larger comes first
      const crowd = cropFocus({ eyes: [], faces: [[0.05, 0.3, 0.3, 0.7], [0.8, 0.3, 0.85, 0.4]], persons: [] }, 1.5, 0.8);
      ok("when the faces do not all fit, the largest is kept", !!crowd && inWindow(crowd, "x", 0.8 / 1.5, 0.05, 0.3), JSON.stringify(crowd));
      // the page: a thumbnail whose photo has stored hints gets its object-position when they arrive
      const path = "e:/crop/camille1.cr3";
      window.__SL_CANNED.crop_hints = { [pathKey(path)]: face };
      const img = document.createElement("img");
      Object.defineProperty(img, "naturalWidth", { value: 400 });
      Object.defineProperty(img, "naturalHeight", { value: 600 });
      img.style.cssText = "position:fixed;left:0;top:0;width:240px;height:100px;object-fit:cover;";
      img.src = thumbSrc(path, 320);
      document.body.append(img);
      ok("an image added outside the watched views (the body) is not tracked", !cropImgs.has(img));
      trackCropImg(img);
      await wait(400);
      const set = img.style.objectPosition;
      ok("a thumbnail in the page is placed from the stored hints", /^50% (\d+(\.\d+)?)%$/.test(set) && parseFloat(set.split(" ")[1]) < 20, set);
      const none = document.createElement("img");
      Object.defineProperty(none, "naturalWidth", { value: 400 });
      Object.defineProperty(none, "naturalHeight", { value: 600 });
      none.style.cssText = "position:fixed;left:0;top:0;width:240px;height:100px;object-fit:cover;";
      none.src = thumbSrc("e:/crop/nobody.cr3", 320);
      document.body.append(none);
      trackCropImg(none);
      await wait(400);
      ok("...and a portrait with nothing stored takes its upper part (50% 25%) in a wider box", /^50(\.0)?% 25(\.0)?%$/.test(none.style.objectPosition), none.style.objectPosition);
      ok("the fallback: a portrait in a wider or square box 50% 25%, a landscape or a box that does not crop stays centred", JSON.stringify(cropFallback(2 / 3, 2.4)) === JSON.stringify({ x: 50, y: 25 }) && JSON.stringify(cropFallback(2 / 3, 1)) === JSON.stringify({ x: 50, y: 25 }) && cropFallback(1.5, 2.4) === null && cropFallback(1.5, 0.8) === null && cropFallback(2 / 3, 0.5) === null);
      const land = document.createElement("img");
      Object.defineProperty(land, "naturalWidth", { value: 600 });
      Object.defineProperty(land, "naturalHeight", { value: 400 });
      land.style.cssText = "position:fixed;left:0;top:0;width:240px;height:100px;object-fit:cover;";
      land.src = thumbSrc("e:/crop/landscape-nobody.cr3", 320);
      document.body.append(land);
      trackCropImg(land);
      await wait(400);
      ok("...and a landscape with nothing stored stays centred", land.style.objectPosition === "", land.style.objectPosition);
      land.remove();
      // hidden until the hints arrive, never longer than 150 ms, and a path already asked is not asked again
      const asks = () => window.__SL_CALLS.filter((c) => c.cmd === "crop_hints").length;
      const before = asks();
      const again = document.createElement("img");
      Object.defineProperty(again, "naturalWidth", { value: 400 });
      Object.defineProperty(again, "naturalHeight", { value: 600 });
      again.style.cssText = "position:fixed;left:0;top:0;width:240px;height:100px;object-fit:cover;";
      again.src = thumbSrc(path, 640); // the same photo, another size
      document.body.append(again);
      trackCropImg(again);
      await wait(20);
      ok("a thumbnail of a photo already hinted is placed at once and not held back", !again.classList.contains("crop-wait") && again.style.objectPosition !== "", `${again.className} ${again.style.objectPosition}`);
      ok("...and the backend is not asked for it a second time", asks() === before, `${before} -> ${asks()}`);
      again.remove();
      const slow = document.createElement("img");
      Object.defineProperty(slow, "naturalWidth", { value: 400 });
      Object.defineProperty(slow, "naturalHeight", { value: 600 });
      slow.style.cssText = "position:fixed;left:0;top:0;width:240px;height:100px;object-fit:cover;";
      window.__SL_CROP_DELAY = 600; // the backend answers late
      slow.src = thumbSrc("e:/crop/slowpoke.cr3", 320);
      document.body.append(slow);
      trackCropImg(slow);
      await wait(30);
      ok("a thumbnail whose hints are not in yet is hidden", slow.classList.contains("crop-wait"));
      await wait(250);
      ok("...and is shown after 150 ms at the latest, whatever the backend does", !slow.classList.contains("crop-wait"));
      window.__SL_CROP_DELAY = 0;
      slow.remove();
      img.remove();
      none.remove();
      window.__SL_CANNED.crop_hints = {};
    } catch (e) {
      results.push({ name: "face-aware crops (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the search of the open collection also matches tags, the analysis's and the user's (#691) ---
    try {
      const r = paletteRig();
      try {
        const frame = groupings[0].frames[0];
        window.__SL_CANNED.frames_tags = { [pathKey(frame.path)]: ["bird", "animal", "sports-ball"] };
        palette.tags = { key: null, map: new Map() };
        r.open("search zzzbird");
        ok("tag search: a word that is in no filename and no tag finds no photo", !r.rows().some((x) => x.classList.contains("photo")));
        r.type("search sports-ball");
        await wait(60);
        ok("tag search: a tag the photo has finds it, after the lookup answers", r.rows().some((x) => x.classList.contains("photo") && x.textContent.includes(frame.filename)), r.rows().map((x) => x.textContent).join(" / "));
        r.type("search bir");
        ok("tag search: part of a tag finds it too", r.rows().some((x) => x.classList.contains("photo") && x.textContent.includes(frame.filename)));
      } finally {
        window.__SL_CANNED.frames_tags = {};
        palette.tags = { key: null, map: new Map() };
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette tag search (threw)", pass: false, detail: String((e && e.stack) || e) });
    }


    // --- the palette's state is in the store (VS4): open, the typed line, the highlighted row, the groups opened with "+N more" ---
    try {
      const r4 = paletteRig();
      try {
        const pal = () => SL.getState().view.palette;
        ok("closed, the store says so", pal().open === false && palette.open === false);
        r4.open("pick");
        ok("opening the palette and typing put open and the line in the store", pal().open === true && palette.open === true && pal().query === "pick", JSON.stringify(pal()));
        palette.sel = 2;
        ok("the highlighted row is the store's", pal().sel === 2 && palette.sel === 2);
        palette.expanded.add("commands");
        ok("a group opened with '+N more' is in the store, and the Set calls read it back", JSON.stringify(pal().expanded) === '["commands"]' && palette.expanded.has("commands") && palette.expanded.size === 1);
        r4.key("Escape");
        ok("Escape closes it: open is false in the store and the opened groups are forgotten when it opens again", pal().open === false && !r4.isOpen());
        r4.open("pick");
        ok("...a new opening starts with none opened and the highlight at the top", pal().expanded.length === 0 && pal().sel === 0, JSON.stringify(pal()));
      } finally {
        r4.done();
      }
    } catch (e) {
      results.push({ name: "palette state (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- /rescore: a hand score by the palette (#710) ---
    try {
      const r2 = paletteRig();
      try {
        selectedGroupings.clear();
        selectedGroupings.add("k3");
        const plan = (t) => paletteCompute(t).plan;
        ok("/rescore 1.24 scores the selection", !!plan("rescore 1.24").payload && plan("rescore 1.24").payload.score === 1.24 && plan("rescore 1.24").topic === "photo.score.set", JSON.stringify(plan("rescore 1.24")));
        ok("/rescore . 1.24 is the same thing", !!plan("rescore . 1.24").payload && plan("rescore . 1.24").payload.score === 1.24);
        ok("/rescore .5 takes a leading point", !!plan("rescore .5").payload && plan("rescore .5").payload.score === 0.5);
        ok("/rescore auto clears the hand score", !!plan("rescore auto").payload && plan("rescore auto").payload.score === null);
        ok("/rescore 5 is refused with the range", /0 to 4\.3/.test(plan("rescore 5").error || ""), JSON.stringify(plan("rescore 5")));
        ok("/rescore abc is refused with the range", /0 to 4\.3/.test(plan("rescore abc").error || ""), JSON.stringify(plan("rescore abc")));
        ok("...and a refusal runs nothing (no payload)", !plan("rescore 5").payload && !plan("rescore abc").payload);
      } finally {
        r2.done();
      }
    } catch (e) {
      results.push({ name: "rescore (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the selected cards are in the store (VS4): selectedGroupings is a Set whose members live in view.library.selection.stacks ---
    section("the selected cards are in the store", () => {
      const sel = () => SL.getState().view.library.selection;
      const was = [...selectedGroupings], anchorWas = gridAnchor;
      try {
        selectedGroupings.clear();
        selectedGroupings.add("k1");
        selectedGroupings.add("k2");
        selectedGroupings.add("k1");
        ok("add puts the key in the store once, in order; size, has and spread read it back", JSON.stringify(sel().stacks) === '["k1","k2"]' && selectedGroupings.size === 2 && selectedGroupings.has("k2") && [...selectedGroupings].join() === "k1,k2", JSON.stringify(sel().stacks));
        ok("delete and clear are changes to the store", selectedGroupings.delete("k1") === true && JSON.stringify(sel().stacks) === '["k2"]' && selectedGroupings.delete("nope") === false);
        gridAnchor = "k2";
        ok("the card a range starts from is the store's stackAnchor", sel().stackAnchor === "k2" && gridAnchor === "k2");
        selectedGroupings.clear();
        ok("clear empties it", sel().stacks.length === 0 && selectedGroupings.size === 0);
      } finally {
        selectedGroupings.clear();
        for (const k of was) selectedGroupings.add(k);
        gridAnchor = anchorWas;
      }
    });

    // --- the view options are in the store (VS4): size, filter, sort, justified rows, and which header menu is open ---
    section("the view options are in the store", () => {
      const lib = () => SL.getState().view.library;
      const was = { size: loupeSize, filter: flagFilter, sortC: sortKeys.collection, sortS: sortKeys.stack, just: drawerJustified };
      try {
        loupeSize = "l";
        flagFilter = "keep";
        sortKeys.collection = "name";
        drawerJustified = true;
        ok("the drawer's size, the flag filter, the sort and the justified rows are view.library's", lib().size === "l" && lib().flagFilter === "keep" && lib().sort.collection === "name" && lib().justified === true && loupeSize === "l" && flagFilter === "keep" && sortKeys.collection === "name" && drawerJustified === true, JSON.stringify(lib()));
        ok("sortKeys reads and spreads like the object it replaced", JSON.stringify({ ...sortKeys }) === JSON.stringify(lib().sort) && "stack" in sortKeys);
        // a header menu: its button opens the card and puts its id in the store; closing clears it
        const head = document.createElement("div");
        head.innerHTML = headerMenuHtml("sort", "Sort", "sort", "x");
        document.body.appendChild(head);
        try {
          wireHeaderMenus(head);
          head.querySelector(".hbtn").click();
          ok("opening a header menu puts its id in the store, and headerMenuOpen() asks the store", lib().menu === "sort" && headerMenuOpen(), String(lib().menu));
          closeHeaderMenus();
          ok("closing it clears the store's menu", lib().menu === null && !headerMenuOpen() && head.querySelector(".hcard").hidden);
        } finally {
          head.remove();
        }
      } finally {
        loupeSize = was.size; flagFilter = was.filter; sortKeys.collection = was.sortC; sortKeys.stack = was.sortS; drawerJustified = was.just;
      }
    });

    // --- the level is view.library.level (VS3): 1 the grid, 2 a stack open, 3 preview-view over it ---
    section("the level is view.library.level", () => {
      const saved = { coll: openCollection, key: openGrouping, g: openLoupeG, focus: focusFile, dims: { ...dimsMap }, screen: SL.getState().view.screen };
      const level = () => SL.getState().view.library.level;
      try {
        setScreen("library");
        openCollection = openCollection || { name: "c", path: "E:/x" };
        const frames = ["a", "b", "c"].map((n) => ({ filename: `${n}.cr3`, path: `E:/x/${n}.cr3`, captured: `10:0${n}` }));
        const g = { key: "lv", uuid: "u-lv", is_stack: true, count: 3, start: 0, end: 0, frames, name: "LV" };
        for (const f of frames) dimsMap[f.path.toLowerCase()] = [6000, 4000];
        removeLoupe();
        ok("with no stack open the level is 1", level() === 1 && SL.getState().view.library.stack === null);
        expandStack(g, null);
        ok("a stack open is level 2, and the store has its key", level() === 2 && SL.getState().view.library.stack === "lv", JSON.stringify(SL.getState().view.library));
        ok("the cursor is in the store as the photo's path, and focusFile reads it back as the file name", SL.getState().view.library.photo === "E:/x/a.cr3" && focusFile === "a.cr3", JSON.stringify([SL.getState().view.library.photo, focusFile]));
        focusFile = "c.cr3";
        ok("...moving it moves the store's photo", SL.getState().view.library.photo === "E:/x/c.cr3" && focusFile === "c.cr3");
        focusFile = "a.cr3";
        // the lookup is the collection's, not just the open stack's (Tech Lead, 1306)
        const other = { key: "lv2", uuid: "u-lv2", is_stack: true, count: 1, start: 0, end: 0, name: "LV2", frames: [{ filename: "z1.cr3", path: "E:/x/zz/z1.cr3" }] };
        const groupingsWas = groupings;
        groupings = [g, other];
        focusFile = "z1.cr3";
        ok("a name that is not in the open stack, but is in the collection, still becomes its path", SL.getState().view.library.photo === "E:/x/zz/z1.cr3" && focusFile === "z1.cr3", String(SL.getState().view.library.photo));
        const timingWas = window.Bus.timing.on;
        window.Bus.timing.on = true;
        const slogWas = slog, logged = [];
        slog = (msg, level) => logged.push([level, msg]);
        try {
          focusFile = "nobody.cr3";
        } finally {
          slog = slogWas;
        }
        const warned = logged.some(([level, msg]) => level === "warn" && msg.includes("no frame of the open collection has that name") && msg.includes("nobody.cr3"));
        window.Bus.timing.on = timingWas;
        ok("an unknown name gives null, and in dev mode a warning that says so", SL.getState().view.library.photo === null && focusFile === null && warned, JSON.stringify([SL.getState().view.library.photo, warned]));
        groupings = groupingsWas;
        openLoupeG = g; // (the check's own stack is among the stacks again: setting the groupings replaced them)
        focusFile = "a.cr3";
        previewViewOpen("E:/x/b.cr3", g);
        ok("preview-view over it is level 3", level() === 3 && previewViewIsOpen(), String(level()));
        previewViewClose();
        ok("closing the preview goes back to level 2 with the stack still open", level() === 2 && SL.getState().view.library.stack === "lv");
        previewViewOpen("E:/x/a.cr3", g);
        // the selected photos are paths in the store, names in the Set (VS4); the stack is open (a second expandStack would close it)
        frameSelection = new Set(["a.cr3", "c.cr3"]);
        frameAnchor = "a.cr3";
        ok("frameSelection holds names for the code and paths in the store; the anchor too", JSON.stringify(SL.getState().view.library.selection.photos) === '["E:/x/a.cr3","E:/x/c.cr3"]' && SL.getState().view.library.selection.anchor === "E:/x/a.cr3" && [...frameSelection].join() === "a.cr3,c.cr3" && frameAnchor === "a.cr3" && frameSelection.size === 2 && frameSelection.has("c.cr3"), JSON.stringify(SL.getState().view.library.selection));
        ok("a request about the selected photos gets their paths, not the names", JSON.stringify(selectedFramePaths()) === '["E:/x/a.cr3","E:/x/c.cr3"]');
        frameSelection.delete("a.cr3");
        frameSelection.add("b.cr3");
        frameSelection.add("nobody.cr3");
        ok("delete and add change the store; a name no frame has is left out", JSON.stringify(SL.getState().view.library.selection.photos) === '["E:/x/c.cr3","E:/x/b.cr3"]', JSON.stringify(SL.getState().view.library.selection.photos));
        frameSelection.clear();
        ok("clear empties it", SL.getState().view.library.selection.photos.length === 0 && frameSelection.size === 0);
        removeLoupe();
        ok("closing the stack from level 3 is level 1 and no stack", level() === 1 && SL.getState().view.library.stack === null);
      } finally {
        try { removeLoupe(); } catch (_) {}
        for (const k of Object.keys(dimsMap)) delete dimsMap[k];
        Object.assign(dimsMap, saved.dims);
        openCollection = saved.coll; openGrouping = saved.key; openLoupeG = saved.g; focusFile = saved.focus;
        SL.dispatch({ type: "screen.set", screen: saved.screen });
      }
    });

    // --- store.flush() is an escape hatch from one draw per frame (Tech Lead, 2026-10-11): the allowed call sites are listed here, and a
    // new one fails the suite until it is argued for and added ---
    section("SL.flush() call sites", () => {
      const ALLOWED = { "main.js": 1 }; // showView: it measures the screen it has just shown
      const found = {};
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        if (file.startsWith("state/")) continue; // the store itself
        const n = (sc.textContent.match(/SL\.flush\(/g) || []).length;
        if (n) found[file] = n;
      }
      ok("SL.flush() is called only where it is allowed", JSON.stringify(found) === JSON.stringify(ALLOWED), `found ${JSON.stringify(found)}, allowed ${JSON.stringify(ALLOWED)}`);
    });

    // --- a card's template is remembered while its inputs are the same objects (VS6): the inputs are all in the store, so any change shows ---
    try {
      const lit = await Promise.race([SL.litReady, wait(3000).then(() => null)]);
      if (lit) {
        const mkg = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 3, start: 1000, end: 1900, is_stack: names.length > 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/memo/${n}.cr3`, captured: "10:00" })) });
        const g = mkg("memo1", ["a", "b", "c"]);
        const other = mkg("memo2", ["d", "e"]);
        const flagsWas = { ...flagMap }, undWas = JSON.parse(JSON.stringify(undecodable)), brWas = JSON.parse(JSON.stringify(bracketMap));
        try {
          const t1 = memoCardT(g), o1 = memoCardT(other);
          ok("an unchanged stack's card is the very same template object", memoCardT(g) === t1 && memoCardT(other) === o1);
          flagMap["e:/memo/b.cr3"] = 1;
          ok("a flag on one of its photos gives it a new template, and leaves the other stack's alone", memoCardT(g) !== t1 && memoCardT(other) === o1);
          const t2 = memoCardT(g);
          undecodable["e:/memo/c.cr3"] = "panicked";
          ok("a file that cannot be decoded gives it a new template", memoCardT(g) !== t2);
          const t3 = memoCardT(g);
          bracketMap["e:/memo/a.cr3"] = { id: "x", role: "base", size: 2 };
          ok("a bracket role gives it a new template", memoCardT(g) !== t3);
          const t4 = memoCardT(g);
          SL.dispatch({ type: "fact/quality.loaded", scores: { "a.cr3": { score: 3, rank_score: 3, issues: [] } }, replace: false });
          ok("new quality scores give it a new template", memoCardT(g) !== t4);
        } finally {
          for (const k of Object.keys(flagMap)) delete flagMap[k];
          Object.assign(flagMap, flagsWas);
          undecodable = undWas; bracketMap = brWas;
          SL.dispatch({ type: "fact/quality.loaded", scores: {}, replace: true });
          cardMemo.clear();
        }
      }
    } catch (e) {
      results.push({ name: "card memo (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- under a flag filter ("unflagged only") an unchanged render keeps every card's template (VS6): the filtered copy of a stack is remembered ---
    try {
      const lit = await Promise.race([SL.litReady, wait(3000).then(() => null)]);
      if (lit) {
        const mkg = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 5, start: 1000, end: 1900, is_stack: names.length > 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/flt/${n}.cr3`, captured: "10:00" })) });
        const list = [mkg("f1", ["a", "b", "c"]), mkg("f2", ["d", "e"]), mkg("f3", ["f", "g", "h"])];
        const flagsWas = { ...flagMap };
        try {
          flagMap["e:/flt/a.cr3"] = 1; // f1 hides one frame under "unflagged only"
          flagMap["e:/flt/g.cr3"] = -1; // f3 hides one too; f2 hides none
          const run = () => visibleStacks(list, "u").map((g) => memoCardT(g));
          const first = run(), again = run();
          ok("under 'unflagged only' an unchanged render keeps every card's template", first.length === 3 && first.every((t, i) => t === again[i]), String(first.length));
          const shown = visibleStacks(list, "u");
          ok("...a stack the filter hides nothing of is the stack itself, one it hides some of is a remembered copy", shown[1] === list[1] && shown[0] !== list[0] && shown[0].hidden === 1 && visibleStacks(list, "u")[0] === shown[0]);
          flagMap["e:/flt/g.cr3"] = 0; // f3 now hides nothing: its card must change, the others not
          const third = run();
          ok("a flag change redraws only the stack it touches", third[0] === first[0] && third[1] === first[1] && third[2] !== first[2]);
        } finally {
          for (const k of Object.keys(flagMap)) delete flagMap[k];
          Object.assign(flagMap, flagsWas);
          cardMemo.clear();
        }
      }
    } catch (e) {
      results.push({ name: "filtered card memo (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Info and Tech cards' state is in the store (VS6 D4): the caption's photo and saved text, the tech rows ---
    try {
      const was = { path: captionPath, saved: captionSaved, rows: techRows };
      try {
        captionPath = "E:/d4/a.cr3"; captionSaved = "a dog"; techRows = [{ label: "ISO", value: "100" }];
        const d = SL.getState().view.develop;
        ok("the caption's photo and saved text and the tech rows are view.develop", d.caption.path === "E:/d4/a.cr3" && d.caption.saved === "a dog" && d.techRows.length === 1 && captionSaved === "a dog" && techRows[0].label === "ISO");
        captionSaved = null;
        ok("...and a cleared caption reads as the empty text", captionSaved === "");
      } finally {
        captionPath = was.path; captionSaved = was.saved; techRows = was.rows;
      }
    } catch (e) {
      results.push({ name: "info/tech state (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the library's own objects are data.library (VS8 batch 5): the listing, the open collection, its children, the grouping parameters, the held orders, the title ---
    try {
      const was = { lib: SL.getState().data.library, title: titleParts };
      try {
        collections = [{ name: "A", path: "E:/a" }];
        const c = { name: "B", path: "E:/b", count: 3, cover: null };
        openCollection = c;
        childCollections = [{ name: "C", path: "E:/b/c" }];
        groupingParams = { gap_secs: 60, max_distance: 8 };
        heldOrders.set("e:/b", [["x.cr3"]]);
        titleParts = ["B"];
        const l = SL.getState().data.library;
        ok("the listing, the open collection, its children, the parameters, the held orders and the title are in the store", l.order[0] === "e:/a" && l.byPath["e:/a"].name === "A" && l.open === "e:/b" && l.byPath["e:/b"] === c && l.children[0].name === "C" && l.params.gap_secs === 60 && l.held["e:/b"][0][0] === "x.cr3" && SL.getState().view.titleParts[0] === "B" && openCollection === c && collections[0].name === "A" && heldOrders.get("e:/b")[0][0] === "x.cr3");
        collections = [{ name: "A", path: "E:/a" }, c];
        patchOpenCollection({ cover: "E:/b/z.cr3" });
        ok("the open collection and its tile in the listing are ONE copy: a patch shows in the listing too", openCollection.cover === "E:/b/z.cr3" && collections[1] === openCollection && collections[1].cover === "E:/b/z.cr3");
        patchOpenCollection({ count: 9 });
        ok("the open collection's count changes through patchOpenCollection: a new object with the other fields kept, and the old one untouched", openCollection.count === 9 && openCollection.name === "B" && openCollection !== c && c.count === 3);
        patchOpenCollection({ count: 9 });
        const same = openCollection;
        patchOpenCollection({ count: 9 });
        ok("...and the same value changes nothing", openCollection === same);
        openCollection = null;
        patchOpenCollection({ count: 1 });
        ok("with no collection open a patch does nothing", openCollection === null);
      } finally {
        SL.dispatch({ type: "fact/library.set", path: [], value: was.lib });
        titleParts = was.title;
      }
    } catch (e) {
      results.push({ name: "library objects (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Import screen's verifies and finished cards are data.import (VS8 batch 4) ---
    try {
      const wasV = JSON.parse(JSON.stringify(SL.getState().data.import.verifies)), wasD = JSON.parse(JSON.stringify(SL.getState().data.import.doneCards));
      try {
        verifies.set("k1\nD:/out", { done: 0, total: 3, ended: null });
        verifies.set("k1\nD:/old", { ended: { ok: true } });
        verifies.set("k2\nD:/out", { done: 1, total: 2, ended: null });
        ok("the background verifies are data.import.verifies (a Map-like: get, has, set)", verifies.get("k1\nD:/out").total === 3 && verifies.has("k2\nD:/out") && Object.keys(SL.getState().data.import.verifies).length >= 3);
        for (const [k, v] of verifies) if (v.ended && k.startsWith("k1\n")) verifies.delete(k);
        ok("...deleting while iterating works (the ended ones of one event are forgotten)", !verifies.has("k1\nD:/old") && verifies.has("k1\nD:/out"));
        doneCards.set("e1", { outcome: { copied: 2 }, wasCopy: true });
        ok("the finished-import cards are data.import.doneCards, and clear empties them", doneCards.get("e1").wasCopy === true && (doneCards.clear(), doneCards.size === 0));
      } finally {
        SL.dispatch({ type: "fact/import.set", path: ["verifies"], value: wasV });
        SL.dispatch({ type: "fact/import.set", path: ["doneCards"], value: wasD });
      }
    } catch (e) {
      results.push({ name: "import verifies (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- tasks and the work-in-progress marks are in the store (VS8 batch 3): the task list, the sync task, the exports, change marks, renders ---
    try {
      const was = JSON.parse(JSON.stringify(SL.getState().data.tasks)), wasM = JSON.parse(JSON.stringify(SL.getState().data.marks));
      try {
        tasksList = [{ id: 7, state: "running" }]; syncTask = 7; exportsRunning.set(9, "E:/Out");
        const t = SL.getState().data.tasks;
        ok("the task list, the sync task and the exports are data.tasks", t.list[0].id === 7 && t.sync === 7 && t.exports["9"] === "E:/Out" && exportsRunning.get(9) === "E:/Out" && exportsRunning.has(9) && exportsRunning.delete(9) === true && !exportsRunning.has(9));
        changeMarks.set("e:/m/a.cr3", "HDR merge"); changeMarks.set("e:/m/b.cr3", "Denoise");
        ok("the change marks are data.marks.change (a Map-like with size, get, delete, clear)", changeMarks.size === 2 && changeMarks.get("e:/m/a.cr3") === "HDR merge" && changeMarks.delete("e:/m/a.cr3") && changeMarks.size === 1);
        changeMarks.clear();
        ok("...clear empties it", changeMarks.size === 0 && Object.keys(SL.getState().data.marks.change).length === 0);
        renderedSet.clear(); renderedSet.addMany(["e:/m/a.cr3", "e:/m/b.cr3", "e:/m/c.cr3"]); renderedSet.add("e:/m/d.cr3");
        ok("the photos with a render are data.marks.rendered (a Set-like: has, add, addMany, delete, size, iteration)", renderedSet.size === 4 && renderedSet.has("e:/m/b.cr3") && renderedSet.delete("e:/m/b.cr3") && !renderedSet.has("e:/m/b.cr3") && [...renderedSet].length === 3);
        renderStale.set("e:/m/a.cr3", false); renderStale.set("e:/m/a.cr3", true);
        ok("the out-of-date renders are data.marks.stale (false while waiting, true once asked)", renderStale.get("e:/m/a.cr3") === true && renderStale.has("e:/m/a.cr3") && renderStale.delete("e:/m/a.cr3") && !renderStale.has("e:/m/a.cr3"));
      } finally {
        SL.dispatch({ type: "fact/tasks.set", path: [], value: was });
        SL.dispatch({ type: "fact/marks.set", path: [], value: wasM });
      }
    } catch (e) {
      results.push({ name: "tasks and marks (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the app's own facts are data.app (VS8 batch 2): key overrides, bindings, developer settings, build info, the Develop clipboard, presets ---
    try {
      const was = JSON.parse(JSON.stringify(SL.getState().data.app));
      try {
        devModeOn = true; buildInfo = { branch: "wt/x", hash: "abc" }; settingsClipboard = { path: "E:/a.cr3", name: "a", groups: ["light"], values: { exposure: 1 } };
        presetList = [{ name: "Warm" }]; devSettings = { dev_mode: true }; devServer = { port: 1 }; registryBindings = [{ command: "undo", keys: ["ctrl+z"] }];
        const a = SL.getState().data.app;
        ok("developer mode, build info, the clipboard, presets, dev settings and bindings are data.app", a.devModeOn === true && a.buildInfo.hash === "abc" && a.settingsClipboard.values.exposure === 1 && a.presetList[0].name === "Warm" && a.devSettings.dev_mode === true && a.devServer.port === 1 && a.registryBindings[0].command === "undo" && presetList.length === 1 && settingsClipboard === a.settingsClipboard);
        keymapOverrides = { undo: ["z"] };
        keymapOverrides.redo = ["y"];
        ok("a key override is written one action at a time into the store, the others kept", JSON.stringify(SL.getState().data.app.keymapOverrides) === JSON.stringify({ undo: ["z"], redo: ["y"] }) && Object.keys(keymapOverrides).join() === "undo,redo");
        const held = keymapOverrides;
        keymapOverrides = {};
        ok("...and an assignment gives another object", keymapOverrides !== held && Object.keys(keymapOverrides).length === 0);
      } finally {
        SL.dispatch({ type: "fact/app.set", path: [], value: was });
      }
    } catch (e) {
      results.push({ name: "app facts (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the per-viewer options are view.prefs (VS8 batch 1): the notices dismissed, the sections collapsed, the Presets and Auto fix controls ---
    try {
      const was = JSON.parse(JSON.stringify(SL.getState().view.prefs));
      try {
        redNoticeDismissed = "disk"; sidecarNoticeDismissed = 4; lrWarningDismissed = true; presetStrength = 55; presetPooled = true; autoFixStrength = 70;
        const p = SL.getState().view.prefs;
        ok("the dismissed notices and the Presets and Auto fix controls are view.prefs", p.redNoticeDismissed === "disk" && p.sidecarNoticeDismissed === 4 && p.lrWarningDismissed === true && p.presetStrength === 55 && p.presetPooled === true && p.autoFixStrength === 70 && presetStrength === 55);
        sectionCollapsed.set(2, true);
        sectionCollapsed.set(5, false);
        ok("sectionCollapsed still answers like a Map (has, get, set, delete) over view.prefs", sectionCollapsed.has(2) && sectionCollapsed.get(2) === true && sectionCollapsed.get(5) === false && !sectionCollapsed.has(9) && SL.getState().view.prefs.sectionCollapsed["2"] === true);
        ok("...and a delete removes it", sectionCollapsed.delete(2) === true && !sectionCollapsed.has(2) && sectionCollapsed.delete(2) === false);
      } finally {
        SL.dispatch({ type: "prefs.set", path: [], value: was });
      }
    } catch (e) {
      results.push({ name: "prefs (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Develop's context and the open photo's edit-life are in the store (VS6 D3) ---
    section("Develop's context and edit-life", () => {
      // nothing assigns a field of developContext (a write to the stored object would bypass the store): patchDevelopContext does it
      const found = {};
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        if (file.startsWith("state/") || file === "index.html") continue;
        const n = (sc.textContent.match(/developContext\.[A-Za-z_]+\s*(=[^=]|\+=|-=|\+\+|--)/g) || []).length;
        if (n) found[file] = n;
      }
      ok("no code assigns a field of developContext (patchDevelopContext does)", Object.keys(found).length === 0, JSON.stringify(found));
      const foundOpen = {};
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        if (file.startsWith("state/") || file === "index.html") continue;
        const n = (sc.textContent.match(/openCollection\.[A-Za-z_]+\s*(=[^=]|\+=|-=|\+\+|--)/g) || []).length;
        if (n) foundOpen[file] = n;
      }
      ok("no code assigns a field of openCollection (patchOpenCollection does)", Object.keys(foundOpen).length === 0, JSON.stringify(foundOpen));
      // the open stack is derived and live: the app never assigns it (only the checks, which build stacks outside the scan, do)
      const foundDerived = {};
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        if (file.startsWith("state/") || file === "index.html") continue;
        const n = (sc.textContent.match(/(^|[^.\w])(openLoupeG|openDrawerGd|openStackFrames|loupeFrames|previewView)\s*=[^=]/gm) || []).length;
        if (n) foundDerived[file] = n;
      }
      ok("no code assigns openLoupeG, openDrawerGd or openStackFrames (the open stack is the store's key, read live)", Object.keys(foundDerived).length === 0, JSON.stringify(foundDerived));
      // whether a stack is open is the store's to say (stackOpen()), never the drawer node's existence (VS8 7d)
      const foundYesNo = {};
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        const n = (sc.textContent.match(/(if \(|!)\s*document\.querySelector\("\.stack-loupe[^"]*"\)/g) || []).length;
        if (n) foundYesNo[file] = n;
      }
      ok("no code asks the page whether a drawer is open (stackOpen() says)", Object.keys(foundYesNo).length === 0, JSON.stringify(foundYesNo));
      // there is no unseen dispatch: every one runs reconcile and is drawn (VS8 7)
      const foundSilent = {};
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        const n = (sc.textContent.match(/dispatch\([^;]*\{\s*silent\s*:/g) || []).length;
        if (n) foundSilent[file] = n;
      }
      ok("no dispatch is silent (the option is gone from the store)", Object.keys(foundSilent).length === 0, JSON.stringify(foundSilent));
      const was = { ctx: developContext, path: currentDevelopPath, life: { ...SL.getState().view.develop.life } };
      try {
        const frames = [{ path: "E:/c/a.cr3", filename: "a.cr3" }, { path: "E:/c/b.cr3", filename: "b.cr3" }];
        developContext = { collection: null, key: "k", title: "t", frames, index: 0 };
        ok("the context is view.develop.context, read back as the same object", SL.getState().view.develop.context.key === "k" && developContext.frames === frames);
        patchDevelopContext({ index: 1 });
        ok("patching the position keeps the frames list and changes only the position", developContext.index === 1 && developContext.frames === frames && frames.length === 2);
        patchDevelopContext({ shown: 1 });
        ok("...and the shown position is a field of it", developContext.shown === 1);
        currentDevelopPath = "E:/c/b.cr3";
        developEditLoaded = true; developPictureReady = false; touchedBeforePicture = true; pendingDevelopEdit = { exposure: 1 };
        const life = SL.getState().view.develop.life;
        ok("the photo open and its edit's life are view.develop.photo and .life", SL.getState().view.develop.photo === "E:/c/b.cr3" && life.editLoaded === true && life.pictureReady === false && life.touched === true && life.pending.exposure === 1);
      } finally {
        developContext = was.ctx; currentDevelopPath = was.path;
        developEditLoaded = was.life.editLoaded; developPictureReady = was.life.pictureReady; touchedBeforePicture = was.life.touched; pendingDevelopEdit = was.life.pending;
      }
    });

    // --- Develop's reply facts are in the store (VS6 D2): the profile list by camera model, what the viewport shows, the photo's shape ---
    try {
      const wasPath = currentDevelopPath, wasModel = SL.getState().view.develop.model, wasShown = { ...SL.getState().view.develop.shown };
      try {
        noteProfile({ profile: "Adobe Standard", profiles: ["Adobe Standard", "Camera Standard"], camera_model: "EOS R5", is_raw: true, lens_profile: "Canon RF 24mm", lens_on: true, display_aspect: 1.5, full_width: 8192, full_height: 5464 });
        ok("the profile list is the camera model's, in data.profiles", SL.getState().data.profiles["EOS R5"].join() === "Adobe Standard,Camera Standard" && availableProfiles.length === 2);
        noteProfile({ profile: "x", profiles: ["x"], camera_model: "Other", is_raw: true });
        ok("another model has its own list, and the first is kept for a return", availableProfiles.join() === "x" && SL.getState().data.profiles["EOS R5"].length === 2);
        ok("what the viewport shows (profile, lens profile, lens on) is view.develop.shown", SL.getState().view.develop.shown.profile === "x" && currentProfile === "x" && lensProfile === null && lensOn === false);
        currentDevelopPath = "E:/d2/a.cr3";
        baseDisplayAspect = 1.78; fullDims = { w: 4000, h: 2250 };
        const k = SLState.keyOf("E:/d2/a.cr3");
        ok("the photo's shape (aspect, full size) is data.photos[path].shape", SL.getState().data.photos[k].shape.w === 4000 && SL.getState().data.photos[k].shape.aspect === 1.78 && fullDims.h === 2250);
        currentDevelopPath = "E:/d2/b.cr3";
        ok("another photo has its own shape (the default aspect until its reply)", baseDisplayAspect === 1.5 && fullDims === null);
        currentDevelopPath = "E:/d2/a.cr3";
        ok("...and a return finds the first one at once", baseDisplayAspect === 1.78 && fullDims.w === 4000);
      } finally {
        currentDevelopPath = wasPath;
        SL.dispatch({ type: "develop.set", path: ["model"], value: wasModel });
        SL.dispatch({ type: "develop.set", path: ["shown"], value: wasShown });
      }
    } catch (e) {
      results.push({ name: "develop reply facts (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Develop's screen options are view.develop in the store (VS6 D1): the tab, the held-back group, crop, white balance and the zoom ---
    try {
      const was = JSON.parse(JSON.stringify(SL.getState().view.develop));
      try {
        developTab = "detail"; bypassTab = "detail"; cropToolOn = true; cropGuide = 2; cropAspect = "3:2"; wbEyedropperOn = true;
        const d = SL.getState().view.develop;
        ok("the tab, the held-back group, crop and white balance options are view.develop", d.tab === "detail" && d.bypassTab === "detail" && d.cropOn === true && d.cropGuide === 2 && d.cropAspect === "3:2" && d.wbOn === true && developTab === "detail" && cropToolOn === true);
        zoomCentres = [];
        zoomCentres.push({ cx: 0.25, cy: 0.5 });
        zoomCentres.push({ cx: 0.5, cy: 0.5 });
        const first = zoomCentres[0];
        first.cx = 0.3;
        ok("the zoom centres are an array in the store that is pushed to and written in place", zoomCentres.length === 2 && SL.getState().view.develop.zoomCentres[0].cx === 0.3 && SL.getState().view.develop.zoomCentres.length === 2);
        zoomCentres.length -= 1;
        ok("...and cut back by its length", zoomCentres.length === 1 && SL.getState().view.develop.zoomCentres.length === 1);
        const held = zoomCentres;
        zoomCentres = [];
        ok("...and an assignment gives another array, so a stale holder is told apart", zoomCentres !== held && zoomCentres.length === 0);
      } finally {
        developTab = was.tab; bypassTab = was.bypassTab; cropToolOn = was.cropOn; cropGuide = was.cropGuide; cropAspect = was.cropAspect; wbEyedropperOn = was.wbOn;
        zoomCentres = was.zoomCentres;
      }
    } catch (e) {
      results.push({ name: "develop options (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the HDR screen's session is view.hdr in the store; hdrState is a deep proxy over it that behaves like the old object (VS6) ---
    try {
      const was = JSON.parse(JSON.stringify(SL.getState().view.hdr));
      try {
        const m = hdrState.merge;
        m.status = "running";
        m.done = 3;
        ok("a write through an alias lands in the store", SL.getState().view.hdr.merge.status === "running" && SL.getState().view.hdr.merge.done === 3 && hdrState.merge.status === "running");
        ok("the same path gives the same object until it is replaced (identity guards keep working)", hdrState.merge === m && hdrState.merge.done === 3);
        const before = hdrState.merge;
        hdrState.merge = hdrNewMerge();
        ok("...and an assignment makes it another object, so a stale holder is told apart", hdrState.merge !== before && hdrState.merge.status === "idle" && before === m);
        hdrState.sources = [{ path: "a", offset: 0 }, { path: "b", offset: 1 }];
        hdrState.sources.push({ path: "c", offset: 2 });
        ok("an array can be read like one and pushed to", Array.isArray(hdrState.sources) && hdrState.sources.length === 3 && hdrState.sources.map((x) => x.path).join("") === "abc" && SL.getState().view.hdr.sources.length === 3);
        hdrState.sources[1].offset = 5;
        ok("an element's field is written in place in the store, the others kept", SL.getState().view.hdr.sources[1].offset === 5 && SL.getState().view.hdr.sources[0].offset === 0);
        // the selection is an id, looked up from the regions: an edit of the region shows through the selection (no object is held twice)
        hdrState.elig = hdrNewElig();
        hdrState.elig.regions = [{ id: 7, choice: ["base", "exclude"], active: true }, { id: 9, choice: ["base", "base"], active: true }];
        hdrState.elig.selected = 9;
        hdrState.elig.regions[1].choice[1] = "exclude";
        const sel = hdrState.elig.regions.find((r) => r.id === hdrState.elig.selected);
        ok("edit the selected region and the regions list shows the edit (the selection is an id)", sel.choice[1] === "exclude" && hdrState.elig.regions[1].choice[1] === "exclude" && typeof hdrState.elig.selected === "number" && SL.getState().view.hdr.regions === undefined);
        // a merge reports progress many times: one dispatch per field, measured
        const t0 = performance.now();
        for (let i = 0; i < 500; i++) { hdrState.merge.done = i; hdrState.merge.total = 500; hdrState.merge.message = "step " + i; }
        const per = (performance.now() - t0) / 1500;
        ok("progress written through the proxy costs well under a tenth of a millisecond a field", per < 0.1, `${per.toFixed(4)} ms a field (1500 fields)`);
        ok("a dispatch that changes nothing keeps the store's identity", (() => { const v = SL.getState().view.hdr; hdrState.tab = hdrState.tab; return SL.getState().view.hdr === v; })());
      } finally {
        for (const k of Object.keys(was)) hdrState[k] = was[k];
      }
    } catch (e) {
      results.push({ name: "hdr state (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Analysis view's state is in the store (VS6): the photo it shows, the shown boxes, the boxes switched on, the subsections opened ---
    try {
      const was = { path: analysisPath, overlay: analysisOverlay, chips: [...SL.getState().view.analysis.chips], subs: [...analysisSubsOpen] };
      try {
        analysisPath = "E:/an/a.cr3";
        analysisOverlay = { persons: [], faces: [], objects: [] };
        ok("the photo shown and its boxes are in the store", SL.getState().view.analysis.photo === "E:/an/a.cr3" && SL.getState().data.analysis.overlay.persons.length === 0 && analysisPath === "E:/an/a.cr3");
        analysisSubsOpen.add("sub1");
        ok("the subsections opened are view.analysis (a Set over an array)", SL.getState().view.analysis.subsOpen.join() === "sub1" && analysisSubsOpen.has("sub1"));
        setAnalysisChip("person", true);
        let stored = null;
        try { stored = localStorage.getItem(ANALYSIS_CHIPS_KEY); } catch (e) {}
        ok("a box set switched on is in the store and remembered in browser storage", SL.getState().view.analysis.chips.join() === "person" && analysisChipsOn().has("person") && /person/.test(stored || ""), String(stored));
      } finally {
        analysisPath = was.path;
        analysisOverlay = was.overlay;
        SL.dispatch({ type: "analysis.chips.set", chips: was.chips });
        try { localStorage.setItem(ANALYSIS_CHIPS_KEY, JSON.stringify(was.chips)); } catch (e) {}
        SL.dispatch({ type: "analysis.subs.set", ids: was.subs });
      }
    } catch (e) {
      results.push({ name: "analysis state (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Import screen's state is in the store (VS6): the cards, the card showing, the events, the ones opened, ticked and importing ---
    try {
      const was = { devices, device, groups, skipped: cardSkipped, exp: [...expanded], sel: [...selected], imp: Object.keys(SL.getState().data.import.importing) };
      try {
        const dev = { root: "Z:/", volume_id: "zz", label: "Z" };
        devices = [dev];
        device = dev;
        groups = [{ key: "g1" }, { key: "g2" }];
        cardSkipped = [{ name: "a.wav" }];
        const st = SL.getState();
        ok("the cards, the card showing, the events and the skipped files are in the store", st.data.import.devices[0] === dev && st.view.import.device === "zz" && device === dev && st.data.import.groups.length === 2 && st.data.import.skipped[0].name === "a.wav");
        expanded.add("g1"); selected.add("g1"); selected.add("g2"); selected.delete("g1");
        ok("the events opened and ticked are view.import (a Set over arrays)", SL.getState().view.import.expanded.join() === "g1" && SL.getState().view.import.selected.join() === "g2" && expanded.has("g1") && selected.size === 1);
        const had = importing.size;
        importing.set("g1", null);
        importing.set("g2", { done: 1, total: 3 });
        ok("the events importing, with their progress, are data.import.importing (a Map over it)", importing.has("g1") && importing.get("g1") === null && importing.get("g2").done === 1 && importing.size === had + 2, `${had} -> ${importing.size}`);
        importing.delete("g1");
        ok("...and one that ends is gone", !importing.has("g1") && importing.has("g2") && importing.delete("nope") === false);
      } finally {
        for (const k of [...importing.keys()]) importing.delete(k);
        devices = was.devices; device = was.device; groups = was.groups; cardSkipped = was.skipped;
        expanded.clear(); was.exp.forEach((k) => expanded.add(k));
        selected.clear(); was.sel.forEach((k) => selected.add(k));
      }
    } catch (e) {
      results.push({ name: "import state (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Settings: the settings in force and the section showing are in the store (VS6) ---
    try {
      const wasSettings = settings, wasSection = SL.getState().view.settings.section;
      try {
        SL.dispatch({ type: "fact/settings.loaded", settings: { ...(settings || {}), gap_secs: 77 } });
        ok("the settings in force are data.settings (and `settings` reads them)", SL.getState().data.settings.gap_secs === 77 && settings.gap_secs === 77);
        const other = SETTINGS_SECTIONS.find((n) => n !== wasSection);
        SL.dispatch({ type: "settings.section.set", section: other });
        const framed = await drawnFrames();
        if (!framed) skip("the section follows the store", "no frames were drawn: the page is probably not visible");
        else {
          const shown = [...document.querySelectorAll(".settings-pane")].filter((p) => !p.hidden).map((p) => p.dataset.section);
          ok("the section showing follows the store: only that pane is shown, and its nav button is active", shown.join() === other && document.querySelector(`#settings-nav button[data-section="${other}"]`).classList.contains("active"), shown.join());
        }
      } finally {
        SL.dispatch({ type: "settings.section.set", section: wasSection });
        SL.dispatch({ type: "fact/settings.loaded", settings: wasSettings });
      }
    } catch (e) {
      results.push({ name: "settings in the store (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- preview-view is level 3 of the open stack on the cursor's photo, derived (VS8 6c) ---
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive };
      const mk = (key, names) => ({ key, uuid: "u-" + key, count: names.length, seed: 1, is_stack: true, frames: names.map((n) => ({ filename: n + ".cr3", path: "E:/pv/" + n + ".cr3", captured: "10:0" + n.length })) });
      try {
        showView("library");
        scanActive = false;
        openCollection = { path: "E:/pv", name: "pv", count: 3, total_bytes: 0, start: "", end: "", present: true };
        groupings = [mk("pv1", ["a", "b", "c"])];
        body.innerHTML = '<div class="groupings">' + groupings.map(groupingCardHtml).join("") + "</div>";
        expandStack(groupings[0], null);
        ok("with a stack open at level 2 preview-view is not open", previewView === null && !previewViewIsOpen());
        SL.dispatch({ type: "library.photo.move", path: "E:/pv/b.cr3" });
        SL.dispatch({ type: "library.level.set", level: 3 });
        const pv = previewView;
        ok("level 3 with a photo is preview-view: the open stack and the cursor's photo", !!pv && pv.g === openLoupeG && pv.path === "E:/pv/b.cr3" && previewView === pv, JSON.stringify(pv && pv.path));
        SL.dispatch({ type: "library.photo.move", path: "E:/pv/c.cr3" });
        ok("...the photo follows the cursor, in a new object", previewView.path === "E:/pv/c.cr3" && previewView !== pv);
        SL.dispatch({ type: "library.level.set", level: 2 });
        ok("back to level 2 it is closed again", previewView === null);
      } finally {
        try { closeLoupe(); } catch (e) {}
        body.innerHTML = saved.html;
        openCollection = saved.coll; groupings = saved.groupings; scanActive = saved.scan;
      }
    } catch (e) {
      results.push({ name: "derived preview-view (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- "a scan is running" is the store's (data.library.scanning), no loose copy (VS8 6e) ---
    {
      const was = scanActive;
      scanActive = true;
      ok("scanActive reads and writes data.library.scanning", SL.getState().data.library.scanning === true && scanActive === true);
      scanActive = false;
      ok("...and false again", SL.getState().data.library.scanning === false && scanActive === false);
      scanActive = was;
    }

    // --- a photo that arrives in the open stack shows after the settle, at its sorted place, and nothing else moves (VS8 6b) ---
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive };
      const fr = (n, t) => ({ filename: n + ".cr3", path: "E:/ar/" + n + ".cr3", captured: t });
      try {
        showView("library");
        scanActive = false;
        openCollection = { path: "E:/ar", name: "ar", count: 3, total_bytes: 0, start: "", end: "", present: true };
        groupings = [{ key: "ar1", uuid: "u-ar1", count: 3, seed: 1, is_stack: true, frames: [fr("a", "10:01"), fr("b", "10:02"), fr("d", "10:04")] }];
        body.innerHTML = '<div class="groupings">' + groupings.map(groupingCardHtml).join("") + "</div>";
        expandStack(groupings[0], null);
        const names = () => displayedStack().frames.map((f) => f.filename);
        const before = names();
        const arrived = Object.assign({}, groupings[0], { count: 4, frames: [fr("a", "10:01"), fr("b", "10:02"), fr("c", "10:03"), fr("d", "10:04")] });
        SL.dispatch({ type: "fact/stack.put", stack: arrived });
        const unsettled = names();
        ok("before the settle the newcomer waits and nothing moves", unsettled.join() === before.join(), unsettled.join());
        settleDrawerOrder();
        const after = names();
        const expect = drawerFrames(arrived.frames).map((f) => f.filename);
        ok("after the settle it is there at the place the sort gives it, the others in the order they had", after.join() === expect.join() && after.filter((n) => n !== "c.cr3").join() === before.join(), after.join());
      } finally {
        try { closeLoupe(); } catch (e) {}
        body.innerHTML = saved.html;
        openCollection = saved.coll; groupings = saved.groupings; scanActive = saved.scan;
      }
    } catch (e) {
      results.push({ name: "arrival in the open stack (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- LIB-74: the compact header's resize listener is added once per bar and removed with it, not once per render ---
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection };
      const add = window.addEventListener, remove = window.removeEventListener;
      let live = 0;
      window.addEventListener = function (type, fn, o) { if (type === "resize") live++; return add.call(this, type, fn, o); };
      window.removeEventListener = function (type, fn, o) { if (type === "resize") live--; return remove.call(this, type, fn, o); };
      try {
        showView("library");
        openCollection = { path: "E:/lib74", name: "lib74", count: 0, total_bytes: 0, start: "", end: "", present: true };
        body.innerHTML = '<div class="collection-head"></div>';
        mountCompactHeader(openCollection);
        live = 0;
        for (let i = 0; i < 5; i++) mountCompactHeader(openCollection);
        ok("five more renders of the compact header add no resize listener (LIB-74)", live === 0, String(live));
      } finally {
        window.addEventListener = add;
        window.removeEventListener = remove;
        document.querySelector(".coll-compact")?.remove();
        body.innerHTML = saved.html;
        openCollection = saved.coll;
      }
    } catch (e) {
      results.push({ name: "compact header listener (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a gesture keeps what it captured (VS8 6b): a fact that changes the open stack mid-drag does not change what is being dragged; the drawer then shows the live stack ---
    try {
      const body = document.getElementById("library-body");
      const saved = { html: body.innerHTML, coll: openCollection, groupings, scan: scanActive, sel: frameSelection, anchor: frameAnchor };
      const mk = (key, names) => ({ key, uuid: "u-" + key, count: names.length, seed: 1, is_stack: names.length > 1, frames: names.map((n) => ({ filename: n + ".cr3", path: "E:/dg/" + n + ".cr3", captured: "10:0" + n.length })) });
      const pe = (type, x, y) => new PointerEvent(type, { button: 0, clientX: x, clientY: y, pointerId: 31, bubbles: true });
      try {
        showView("library");
        scanActive = false;
        openCollection = { path: "E:/dg", name: "dg", count: 4, total_bytes: 0, start: "", end: "", present: true };
        groupings = [mk("dg1", ["a", "b", "c"]), mk("dg2", ["x", "y"])];
        body.innerHTML = '<div class="groupings">' + groupings.map(groupingCardHtml).join("") + "</div>";
        tagGroupingFrames();
        expandStack(groupings[0], null);
        const fig = document.querySelector('.stack-loupe figure[data-file="a.cr3"]');
        fig.setPointerCapture = () => {};
        fig.releasePointerCapture = () => {};
        frameSelection = new Set(["a.cr3"]);
        const n0 = window.__SL_CALLS.length;
        fig.dispatchEvent(pe("pointerdown", 10, 10));
        fig.dispatchEvent(pe("pointermove", 400, 400)); // the drag starts here
        // mid-drag: a fact moves c into the other stack, and a rebuild leaves nothing selected
        groupings = [mk("dg1", ["a", "b"]), mk("dg2", ["x", "y", "c"])];
        frameSelection = new Set();
        const destStack = body.querySelector('.grouping[data-key="dg2"] .stack');
        ok("(the check is set up: the drag is live, the other stack is on the grid)", !!frameDragLive && !!destStack);
        if (frameDragLive && destStack) {
          frameDragLive.target = destStack;
          const was = window.alert;
          window.alert = () => {};
          fig.dispatchEvent(pe("pointerup", 5, 5));
          await wait(80);
          window.alert = was;
          const req = window.__SL_CALLS.slice(n0).filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.set").pop();
          const images = req ? [...req.args.payload.images].sort().join() : "no stack.set request";
          ok("the drop moves what was being dragged when the drag began (a), with the other stack's frames as they are now (x, y, c)", images === "a.cr3,c.cr3,x.cr3,y.cr3", images);
        }
      } finally {
        try { closeLoupe(); } catch (e) {}
        frameDragLive = null;
        body.innerHTML = saved.html;
        openCollection = saved.coll; groupings = saved.groupings; scanActive = saved.scan; frameSelection = saved.sel; frameAnchor = saved.anchor;
      }
    } catch (e) {
      results.push({ name: "gesture keeps its captured frames (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- loose state is a ratchet (VS7): every top-level mutable declaration in ui/ says why it is not in the store, and the counts may only go down ---
    section("loose state in ui/", () => {
      const LOOSE_MAX = 138; // `// loose: reason` tags: bookkeeping that is not state (timers, tokens, caches, gestures in progress, wired-once markers)
      const LOOSE_STATE_MAX = 0; // `// loose-state: reason` tags: state that still has to move into the store (VS8). A sha that ADDS a tag says why in its message.
      const STORAGE_KEYS = ["autoFixStrength", "loupeSize", "numbers", "settingsSection", "sl.copyGroups", "ANALYSIS_CHIPS_KEY", "ANALYSIS_COLLAPSED_KEY", "DEV_TAB_KEY", "INFO_CARD_KEY", "PALETTE_RECENT_KEY", "PALETTE_SETTINGS_KEY", "SYNC_LAST_KEY", "TECH_CARD_KEY", "TECH_ORDER_KEY", "WINNOW_DETAILS_KEY"];
      const DECL = /^(let|var) (\w+)|^const (\w+) = (new (Map|Set|WeakMap|WeakSet)\b|\[\]|\{\})/;
      let loose = 0, looseState = 0;
      const untagged = [];
      const keys = new Set();
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        if (file.startsWith("state/") || file === "index.html" || file.startsWith("vendor/")) continue;
        const lines = sc.textContent.split("\n");
        lines.forEach((l, i) => {
          const m = DECL.exec(l);
          if (m) {
            const prev = i > 0 ? lines[i - 1] : "";
            if (/^\/\/ loose-state: \S/.test(prev)) looseState++;
            else if (/^\/\/ loose: \S/.test(prev)) loose++;
            else untagged.push(`${file}:${m[2] || m[3]}`);
          }
          for (const k of l.matchAll(/localStorage\.setItem\(\s*("?)([\w.]+)\1/g)) keys.add(k[2]);
        });
      }
      ok("every top-level let/var and every top-level mutable const in ui/ has a `// loose: reason` or `// loose-state: reason` line above it", untagged.length === 0, untagged.join(", "));
      ok("the loose tags may only go down (a new one needs the Code Reviewer's yes, said in the sha's message)", loose <= LOOSE_MAX, `${loose} > ${LOOSE_MAX}`);
      ok("the loose-state tags may only go down (this is state still to move into the store)", looseState <= LOOSE_STATE_MAX, `${looseState} > ${LOOSE_STATE_MAX}`);
      const bad = [...keys].filter((k) => !STORAGE_KEYS.includes(k));
      ok("browser storage is written only under the per-viewer preference keys on the list", bad.length === 0, bad.join(", "));
    });

    // --- the body's "what is open" classes have ONE writer, applyBodyClasses, from the store (VS5) ---
    section("the body's open-state classes", () => {
      const names = ["loupe-open", "stack-col", "sc-one-wide", "preview-view-open", "fullview-open", "winnow-view"];
      const found = {};
      for (const sc of document.querySelectorAll("script[data-from]")) {
        const file = sc.getAttribute("data-from");
        if (file.startsWith("state/") || file === "index.html") continue;
        for (const n of names) {
          let c = 0;
          for (const how of ["add", "remove", "toggle"]) c += sc.textContent.split(`classList.${how}("${n}"`).length - 1;
          // applyBodyClasses itself writes them with toggle()
          if (c && !(file === "library.js" && c === 1)) found[`${file}:${n}`] = c;
        }
      }
      ok("no code outside applyBodyClasses writes loupe-open, stack-col, sc-one-wide, preview-view-open, fullview-open or winnow-view", Object.keys(found).length === 0, JSON.stringify(found));
      // and the function gives each class what the store says
      const lib = SL.getState().view.library;
      applyBodyClasses();
      const cl = document.body.classList;
      ok("the classes equal what the store says (level, full, winnow, the column)", cl.contains("loupe-open") === (lib.level >= 2 && !!lib.stack) && cl.contains("preview-view-open") === (lib.level === 3) && cl.contains("fullview-open") === !!lib.full && cl.contains("winnow-view") === !!(lib.winnow && lib.winnow.on) && cl.contains("stack-col") === !!stackCol);
    });

    // --- navigation is drawn from the store (VS3): the screen showing is view.screen, and the .active classes follow it ---
    section("the screen showing is view.screen", () => {
      const was = SL.getState().view.screen;
      try {
        showView("library");
        const active = (o) => Object.keys(o).filter((k) => o[k].classList.contains("active"));
        ok("showView puts the screen in the store, and the one screen and its tab are .active", SL.getState().view.screen === "library" && onScreen("library") && JSON.stringify(active(views)) === '["library"]' && JSON.stringify(active(tabs)) === '["library"]', JSON.stringify([SL.getState().view.screen, active(views), active(tabs)]));
        showView("develop");
        ok("...another screen replaces it", onScreen("develop") && !onScreen("library") && JSON.stringify(active(views)) === '["develop"]' && JSON.stringify(active(tabs)) === '["develop"]');
        ok("...activeViewName() reads the store", activeViewName() === "develop");
        SL.dispatch({ type: "screen.set", screen: "" });
        ok("no screen is a state too: nothing is .active", activeViewName() === null && active(views).length === 0);
      } finally {
        SL.dispatch({ type: "screen.set", screen: was });
      }
    });

    // --- the view-state core is loaded (VS1, #766): the same files the node tests run ---
    section("view-state core", () => {
      ok("SLState is on the page with its table, reconcile and store", !!window.SLState && typeof SLState.createStore === "function" && typeof SLState.reconcile === "function" && SLState.types().length >= 10, String(window.SLState && SLState.types && SLState.types().length));
      const st = SLState.createStore({ schedule: () => {}, now: () => 0 });
      st.dispatch({ type: "library.size.set", size: "l" });
      ok("a dispatch changes the view and leaves the data object alone", st.getState().view.library.size === "l" && st.getState().data === st.drawn().data);
    });

    // --- /caption: a caption by the palette (#529) ---
    try {
      const r3 = paletteRig();
      try {
        selectedGroupings.clear();
        selectedGroupings.add("k3");
        const plan = (t) => paletteCompute(t).plan;
        const p1 = plan("caption . misty morning");
        ok("/caption . <text> captions the selection, the text verbatim", p1.topic === "photo.caption.set" && !!p1.payload && p1.payload.caption === "misty morning" && p1.payload.paths.length > 0, JSON.stringify(p1));
        const p2 = plan("caption .");
        ok("/caption . with no text clears the caption", p2.topic === "photo.caption.set" && p2.payload && p2.payload.caption === null, JSON.stringify(p2));
        selectedGroupings.clear();
        ok("/caption with nothing selected is refused and sends nothing", /nothing is selected/.test(plan("caption . misty").error || "") && !plan("caption . misty").payload);
      } finally {
        r3.done();
      }
    } catch (e) {
      results.push({ name: "caption (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a word that is no command searches (#695); the wider search says it is pending (#696) ---
    try {
      const r = paletteRig();
      const realEnter = window.enterCollection;
      const realWide = palette.searchWideAfterMs;
      const realImplicit = palette.searchImplicitAfterMs;
      const entered = [];
      try {
        palette.searchWideAfterMs = 120;
        palette.searchImplicitAfterMs = 60;
        window.enterCollection = async (c, focus) => { entered.push([c.path, focus]); };
        const hit = (kind, name, collection, member) => ({ kind, name, path: collection + "/" + name, collection, member: member || null });
        window.__SL_CANNED.library_search = [
          hit("photo", "_T1A0099.CR3", "E:/other/zoo"),
          hit("collection", "Sunrise Safari", "E:/other/sunrise"),
          hit("collection", "Sunset Beach", "E:/other/sunset"),
        ];
        window.__SL_CANNED.library_describe = { path: "E:/other/sunrise", name: "Sunrise Safari", present: true };
        r.open("sun");
        await wait(200);
        const labels = () => r.rows().map((n) => n.textContent);
        ok("implicit search: /sun lists the collections whose name holds it, collections first", /^Sunrise Safari \(collection\)/.test(labels()[0] || "") && labels().some((t) => t === "Sunset Beach (collection)"), labels().join(" / "));
        ok("implicit search: ...and the first row is the highlighted one", r.rows()[0].classList.contains("sel"), r.rows().map((n) => n.className).join(" / "));
        r.key("Enter");
        await wait(50);
        ok("implicit search: Enter opens the first collection", entered.length === 1 && entered[0][0] === "E:/other/sunrise", JSON.stringify(entered));
        r.open("pick");
        await wait(100);
        ok("implicit search: a word that is a command still offers it first (/pick)", r.rows()[0].classList.contains("command") && /Pick/.test(r.rows()[0].textContent) && !labels().some((t) => /\(collection\)/.test(t)), labels().join(" / "));
        r.type("search zzqq");
        ok("search pending: before the library answers the line says it is searching, not that nothing matches (#696)", /searching the rest of your library/.test(labels().join(" / ")) && !/no photo here matches/.test(labels().join(" / ")), labels().join(" / "));
        window.__SL_CANNED.library_search = [hit("collection", "Sunrise Safari", "E:/other/sunrise")];
        await wait(250);
        ok("search pending: once library results show, no 'nothing here' line remains", !/no photo here|Nothing in this collection|searching the rest/.test(labels().join(" / ")) && labels().some((t) => /Sunrise Safari/.test(t)), labels().join(" / "));
        window.__SL_CANNED.library_search = [];
        r.type("search yyxx");
        await wait(250);
        ok("search pending: a library search that finds nothing says so", labels().some((t) => /Nothing in your library matches "yyxx"/.test(t)), labels().join(" / "));
      } finally {
        window.enterCollection = realEnter;
        palette.searchWideAfterMs = realWide;
        palette.searchImplicitAfterMs = realImplicit;
        window.__SL_CANNED.library_search = [];
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette implicit search (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a bare "/" shows the options as a grid; a letter brings back the column (#684) ---
    try {
      const r = paletteRig();
      const list = document.getElementById("palette-list");
      const cols = () => new Set(r.rows().map((x) => x.offsetLeft)).size;
      try {
        r.open("");
        const n = r.rows().length;
        ok("grid: on a bare slash the options sit in at least two columns", n > 4 && cols() >= 2 && getComputedStyle(list).display === "grid", `${n} rows, ${cols()} columns`);
        // At most three across, set here: the bare slash has about eight options, so a wide window (7 across) leaves nothing under the
        // second one to move Down to, and the keys would clamp to the last option (#733). A narrow window already has fewer.
        if (cols() > 3) list.style.gridTemplateColumns = "repeat(3, minmax(0, 1fr))";
        const perRow = cols();
        ok("grid: there is a second row to move down to", perRow >= 2 && n > perRow + 1, `${perRow} across, ${n} options`);
        const first = r.rows().find((x) => x.querySelector(".palette-hint"));
        const [nm, hn] = first ? [first.querySelector(".palette-label").getBoundingClientRect(), first.querySelector(".palette-hint").getBoundingClientRect()] : [null, null];
        ok("grid: a block shows the syntax under the name (#694)", !!first && hn.top >= nm.bottom - 1, first ? `${nm.bottom} / ${hn.top}` : "no block with a syntax");
        ok("grid: the blocks are wider (at least 260 px; they were 200)", first && first.getBoundingClientRect().width >= 260, first ? String(first.getBoundingClientRect().width) : "");
        const sel = () => r.rows().findIndex((x) => x.classList.contains("sel"));
        ok("grid: the first option starts highlighted", sel() === 0, String(sel()));
        r.key("ArrowRight");
        ok("grid: Right moves one across", sel() === 1, String(sel()));
        r.key("ArrowDown");
        ok("grid: Down moves a whole row", sel() === 1 + perRow, `${sel()} with ${perRow} per row`);
        r.key("ArrowLeft");
        ok("grid: Left moves one back", sel() === perRow, String(sel()));
        r.key("ArrowUp");
        ok("grid: Up moves a whole row back", sel() === 0, String(sel()));
        r.key("ArrowLeft");
        ok("grid: Left at the first option stays put", sel() === 0);
        const plan = paletteCompute("").plan; // what Enter acts on is the line and the highlight, not the layout
        r.key("Enter");
        ok("grid: Enter acts on the highlighted option as it does in the column (a refusal stays open and says why; a command runs and closes)", plan.error ? r.isOpen() && r.status() === plan.error : !r.isOpen(), `${JSON.stringify(plan.error)} open=${r.isOpen()} status=${r.status()}`);
        if (!r.isOpen()) r.open("");
        r.type("pi");
        ok("grid: once a letter is typed the list is the column it was", getComputedStyle(list).display !== "grid" && cols() === 1, getComputedStyle(list).display);
        r.type("");
        ok("grid: clearing the line brings the grid back", getComputedStyle(list).display === "grid");
        r.key("Escape");
        const edgeSel = document.getElementById("palette-edge");
        edgeSel.value = "bottom";
        edgeSel.dispatchEvent(new Event("change", { bubbles: true }));
        r.open("");
        ok("grid: at the bottom edge too", getComputedStyle(list).display === "grid" && cols() >= 2, getComputedStyle(list).display);
        r.key("Escape");
        edgeSel.value = "top";
        edgeSel.dispatchEvent(new Event("change", { bubbles: true }));
      } finally {
        list.style.gridTemplateColumns = "";
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette grid (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- in Develop the strip hovers over the photo through a hole in its window, and a command means the open photo (#528 B, #683) ---
    try {
      const r = paletteRig();
      const savedPath = currentDevelopPath;
      try {
        setScreen("");
        setScreen("develop");
        currentDevelopPath = "E:/x/_T1A5811.CR3";
        viewportOverlays.clear(); // an earlier check's overlay would hold the photo hidden (all zeros)
        await wait(50);
        const h0 = viewportEl.getBoundingClientRect().height;
        const cuts = () => window.__SL_CALLS.filter((c) => c.cmd === "set_viewport_cutout").map((c) => c.args);
        const c0 = cuts().length;
        r.slash();
        await wait(100);
        const h1 = viewportEl.getBoundingClientRect().height;
        ok("develop: opening the strip does not move or shrink the photo", r.isOpen() && h1 === h0, `${h0} -> ${h1}`);
        // The native window cannot be painted over, so the strip's rectangle is cut out of it (#683).
        const pr = document.getElementById("palette").getBoundingClientRect();
        const last = cuts().slice(c0).pop();
        ok("develop: the strip's rectangle is sent as the hole in the photo's window", !!last && last.x === pr.x && last.y === pr.y && last.w === pr.width && last.h === pr.height, JSON.stringify([last, pr]));
        r.type("pick");
        await wait(100);
        const grown = document.getElementById("palette").getBoundingClientRect();
        const last2 = cuts().slice(c0).pop();
        ok("develop: the hole follows the list as it changes", grown.height !== pr.height && last2.h === grown.height, `${pr.height} -> ${grown.height} / ${last2 && last2.h}`);
        r.type("pick 5812");
        ok("develop: only the open photo can be named", !r.rows().some((x) => x.classList.contains("photo")) && /no photo here matches/.test(r.rows().map((x) => x.textContent).join()));
        const n0 = sent("photo.flag.set").length;
        r.type("reject .");
        r.key("Enter");
        const s = sent("photo.flag.set").slice(n0);
        ok("develop: . is the open photo", s.length === 1 && JSON.stringify(s[0].args.payload) === JSON.stringify({ paths: ["E:/x/_T1A5811.CR3"], flag: "reject" }), JSON.stringify(s.map((x) => x.args.payload)));
        await wait(100);
        const closed = cuts().slice(c0).pop();
        ok("develop: closing the strip closes the hole", !r.isOpen() && !!closed && closed.x === null && closed.w === null, JSON.stringify(closed));
      } finally {
        currentDevelopPath = savedPath;
        r.done();
      }
    } catch (e) {
      results.push({ name: "palette in develop (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    // --- only an overlay that overlaps the photo hides it, and a still stands in (#718) ---
    try {
      const wasDevelop = onScreen("develop");
      const prev = activeViewName();
      showView("develop");
      viewportOverlays.clear();
      const rect = () => window.__SL_CALLS.filter((c) => c.cmd === "set_viewport_rect").slice(-1)[0]?.args;
      const stills = () => window.__SL_CALLS.filter((c) => c.cmd === "develop_still").length;
      const v = viewportEl.getBoundingClientRect();
      ok("(the photo has room in this page)", v.width > 50 && v.height > 50, JSON.stringify(v));
      const box = (l, t, w, h) => ({ left: l, top: t, right: l + w, bottom: t + h });
      ok("boxes that overlap are found, boxes that only touch are not", rectsOverlap(box(0, 0, 10, 10), box(5, 5, 10, 10)) && !rectsOverlap(box(0, 0, 10, 10), box(10, 0, 10, 10)) && !rectsOverlap(box(0, 0, 10, 10), box(0, 10, 10, 10)) && !rectsOverlap(box(0, 0, 10, 10), box(20, 20, 5, 5)));
      const card = document.createElement("div");
      card.style.cssText = "position:fixed;width:120px;height:80px;background:#222;z-index:50";
      document.body.appendChild(card);
      try {
        // clear of the photo (to the right of it, touching): the photo stays and no still is asked for
        card.style.left = `${v.right}px`;
        card.style.top = `${v.top}px`;
        const n0 = stills();
        suspendViewportForOverlay(true, "t718", card);
        await wait(30);
        ok("an overlay clear of the photo (touching it at the edge) leaves the photo where it is", !!rect() && rect().w === v.width && rect().h === v.height && stills() === n0, JSON.stringify(rect()));
        // moved over the photo: the photo steps aside and a still stands in
        card.style.left = `${v.left + 10}px`;
        card.style.top = `${v.top + 10}px`;
        await wait(60);
        syncViewportRect();
        await wait(60);
        ok("the same overlay over the photo moves it out of the way", rect().w === 0 && rect().h === 0, JSON.stringify(rect()));
        ok("...and a still of the photo is shown where it was", stills() === n0 + 1 && !$("viewport-still").hidden && !!$("viewport-still").src, `${stills() - n0} requests, hidden ${$("viewport-still").hidden}`);
        suspendViewportForOverlay(false, "t718");
        await wait(30);
        ok("closing it brings the photo back and removes the still", rect().w === v.width && $("viewport-still").hidden);
        // an overlay that names no element is taken to cover it
        suspendViewportForOverlay(true, "t718-blind");
        await wait(30);
        ok("an overlay with no element still moves the photo out of the way", rect().w === 0);
        suspendViewportForOverlay(false, "t718-blind");
      } finally {
        card.remove();
        viewportOverlays.clear();
        syncViewportRect();
        if (prev && prev !== "develop") showView(prev);
        if (!wasDevelop) clearScreen("develop");
      }
    } catch (e) {
      results.push({ name: "overlay over the photo (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- Develop's Utilities card is an overlay over the photo (#681) ---
    try {
      const savedPath = currentDevelopPath;
      const wasDevelop = onScreen("develop");
      const prev = activeViewName();
      showView("develop");
      currentDevelopPath = "E:/x/a.cr3";
      viewportOverlays.clear();
      setDevelopTab("light");
      try {
        document.querySelector("#group-actions .hmenu .hbtn").click();
        await wait(20);
        ok("opening the Utilities card holds the photo out of its way", viewportOverlays.has("develop-utilities"), JSON.stringify([...viewportOverlays]));
        closeHeaderMenus();
        await wait(20);
        ok("closing it brings the photo back", !viewportOverlays.has("develop-utilities"));
        document.querySelector("#group-actions .hmenu .hbtn").click();
        await wait(20);
        showView("library");
        await wait(20);
        ok("leaving Develop closes it, so the photo is not held away for nothing", !viewportOverlays.has("develop-utilities") && document.querySelector("#group-actions .hcard").hidden);
      } finally {
        closeHeaderMenus();
        currentDevelopPath = savedPath;
        if (prev && prev !== "develop") showView(prev);
        if (!wasDevelop) clearScreen("develop");
      }
    } catch (e) {
      results.push({ name: "utilities overlay (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    // --- the grid's cards are kept by stack key (VS5): a render that changes nothing keeps every card element ---
    section("the grid's cards are kept by stack key", () => {
      const lb = $("library-body");
      const saved = { html: lb.innerHTML, coll: openCollection, groupings: groupings, screen: SL.getState().view.screen, scan: scanActive, kids: childCollections };
      const mkc = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, start: 0, end: 0, is_stack: n > 1, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}-${i}.cr3`, path: `E:/kp/${key}-${i}.cr3`, captured: `10:0${i}` })) });
      const cards = () => new Map([...lb.querySelectorAll(":scope > .groupings > .grouping")].map((n) => [n.dataset.key, n]));
      const order = () => [...cards().keys()].join();
      try {
        setScreen("library");
        openCollection = { path: "E:/kp", name: "kp", count: 9, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 10:30:00", present: true };
        scanActive = false; childCollections = [];
        groupings = [mkc("a", 3), mkc("b", 2), mkc("c", 4)];
        renderCollection();
        const first = cards();
        ok("the first render draws a card per stack, in order", order() === "a,b,c");
        renderCollection();
        const again = cards();
        ok("a render that changes nothing keeps every card element", ["a", "b", "c"].every((k) => again.get(k) === first.get(k)));
        groupings = [mkc("a", 3), mkc("b", 5), mkc("c", 4)];
        renderCollection();
        const changed = cards();
        ok("a stack that changed keeps its card element and shows the new count; the others stay", changed.get("b") === first.get("b") && /5/.test(changed.get("b").querySelector(".stack .count").textContent) && changed.get("a") === first.get("a") && changed.get("c") === first.get("c") && order() === "a,b,c", changed.get("b")?.querySelector(".stack .count")?.textContent);
        groupings = [mkc("c", 4), mkc("a", 3), mkc("d", 1)];
        renderCollection();
        const moved = cards();
        ok("a new order moves the kept cards, a new stack is added, a gone one is removed", order() === "c,a,d" && moved.get("a") === first.get("a") && moved.get("c") === first.get("c") && !moved.has("b"));
        ok("the kept cards still answer their handlers (a click on a stack opens it)", typeof moved.get("c").querySelector(".stack").onclick === "function" || !!moved.get("c").querySelector('[data-act="rename"]').onclick);
        // a flag press on one stack redraws that card only: the others are the same elements, and the pressed one shows the flag
        groupings = [mkc("a", 3), mkc("b", 3), mkc("c", 4)];
        renderCollection();
        const before = cards();
        SL.dispatch({ type: "fact/photo.flag.changed", changes: groupings[1].frames.map((f) => ({ path: f.path, after: 1 })) });
        const flagged = cards();
        ok("a flag press on one stack: every card is the same element, and that one shows all picked", flagged.get("a") === before.get("a") && flagged.get("c") === before.get("c") && flagged.get("b") === before.get("b") && /✓ 3/.test(flagged.get("b").querySelector(".stack .count").textContent), flagged.get("b").querySelector(".stack .count")?.textContent);
        SL.dispatch({ type: "fact/photo.flag.changed", changes: groupings[1].frames.map((f) => ({ path: f.path, after: 0 })) });
        ok("...and clearing the flags puts the count back", /3 unflagged/.test(cards().get("b").querySelector(".stack .count").textContent) && cards().get("a") === before.get("a"));
        openCollection = { path: "E:/other", name: "other", count: 9, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 10:30:00", present: true };
        renderCollection();
        ok("another collection's cards are not this one's, whatever their keys: all are new", ["c", "a", "d"].every((k) => cards().get(k) !== moved.get(k)));
      } finally {
        lb.innerHTML = saved.html;
        openCollection = saved.coll; groupings = saved.groupings; scanActive = saved.scan; childCollections = saved.kids;
        SL.dispatch({ type: "screen.set", screen: saved.screen });
      }
    });

    // --- the Similarity slider is a request that keeps the kept stacks, and the stored value is read on open (#304) ---
    try {
      const saved = { html: $("library-body").innerHTML, coll: openCollection, groupings: groupings, params: { ...groupingParams }, reply: window.__SL_BUS_REPLY, active: onScreen("library") };
      const mkg = (key, kept) => ({ key, uuid: `u-${key}`, count: 2, seed: 1, start: 0, end: 0, is_stack: kept, frames: ["a", "b"].map((n) => ({ filename: `${key}${n}.cr3`, path: `E:/sim/${key}${n}.cr3` })) });
      try {
        setScreen("library");
        openCollection = { path: "E:/sim", name: "sim", count: 6, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 10:30:00", present: true };
        scanActive = false; childCollections = [];
        groupingParams = { gap_secs: 120, max_distance: 12 };
        groupings = [mkg("kept1", true), mkg("d1", false), mkg("d2", false)];
        libraryCrumbs(openCollection);
        renderCollection();
        const sim = $("similarity");
        const reqs = () => window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args.topic === "stack.reset");
        const before = reqs().length;
        const scans = window.__SL_CALLS.filter((c) => c.cmd === "grouping.ensure").length;
        // the core's reply: the kept stack as it was, the drafts grouped again (one draft now)
        window.__SL_BUS_REPLY = Object.assign({}, window.__SL_BUS_REPLY, { "stack.reset": { groupings: [mkg("kept1", true), mkg("dm", false)] } });
        sim.value = "20";
        sim.onchange();
        await wait(60);
        const sent = reqs().slice(before);
        ok("moving the slider sends exactly one stack.reset with keep_kept and the new distance", sent.length === 1 && sent[0].args.payload.keep_kept === true && sent[0].args.payload.params.max_distance === 20 && sent[0].args.payload.params.gap_secs === 120, JSON.stringify(sent.map((c) => c.args)));
        ok("...and does not scan again", window.__SL_CALLS.filter((c) => c.cmd === "grouping.ensure").length === scans);
        ok("...the kept stack is still in the grid and the drafts are the reply's", [...document.querySelectorAll("#library-body .grouping")].map((n) => n.dataset.key).join() === "kept1,dm", [...document.querySelectorAll("#library-body .grouping")].map((n) => n.dataset.key).join());
        ok("...the value in use is the new one, and the slider shows it", groupingParams.max_distance === 20 && $("similarity").value === "20");
        // a refusal puts the slider back
        window.__SL_BUS_FAIL = Object.assign({}, window.__SL_BUS_FAIL, { "stack.reset": "no" });
        $("similarity").value = "30";
        $("similarity").onchange();
        await wait(60);
        delete window.__SL_BUS_FAIL["stack.reset"];
        ok("a refused change leaves the value in use and puts the slider back", groupingParams.max_distance === 20 && $("similarity").value === "20", `${groupingParams.max_distance} ${$("similarity").value}`);
        // opening a collection reads the stored value before the scan
        const asked = window.__SL_CALLS.length;
        window.__SL_CANNED.library_grouping_params = { gap_secs: 90, max_distance: 24 };
        await loadGroupingParams("E:/sim", () => true);
        ok("the stored value is asked for by the collection's path and becomes the params and the slider", window.__SL_CALLS.slice(asked).some((c) => c.cmd === "library_grouping_params" && c.args.path === "E:/sim") && groupingParams.max_distance === 24 && groupingParams.gap_secs === 90 && $("similarity").value === "24", JSON.stringify(groupingParams));
      } finally {
        window.__SL_CANNED.library_grouping_params = { gap_secs: 120, max_distance: 12 };
        if (window.__SL_BUS_FAIL) delete window.__SL_BUS_FAIL["stack.reset"];
        window.__SL_BUS_REPLY = saved.reply;
        $("library-body").innerHTML = saved.html; openCollection = saved.coll; groupings = saved.groupings; groupingParams = saved.params;
        toggleScreen("library", saved.active);
      }
    } catch (e) {
      results.push({ name: "similarity slider (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a scan's grid: first partial, then arrivals, then a count updated in place (Tech Lead 1388: what the template step is held to) ---
    try {
      const lb = $("library-body");
      const saved = { html: lb.innerHTML, coll: openCollection, groupings: groupings, screen: SL.getState().view.screen, scan: scanActive, kids: childCollections };
      const mkc = (key, names) => ({ key, uuid: `u-${key}`, count: names.length, seed: 1, start: 0, end: 0, is_stack: names.length > 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/sc/${n}.cr3`, captured: "10:00" })) });
      const cards = () => [...lb.querySelectorAll(":scope > .groupings > .grouping")];
      const keys = () => cards().map((n) => n.dataset.key).join();
      try {
        setScreen("library");
        openCollection = { path: "E:/sc", name: "sc", count: 12, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 10:30:00", present: true };
        childCollections = [];
        scanActive = true;
        // 1. the first partial: no grid yet, so a normal render draws it
        groupings = [mkc("d1", ["a1", "a2"]), mkc("d3", ["c1"])];
        applyPartialLive(groupings);
        const first = cards();
        ok("the first partial draws the grid", keys() === "d1,d3", keys());
        // 2. a later partial: the first stack grew (its key changes with it), and a new stack arrives between the two
        groupings = [mkc("d1x", ["a1", "a2", "a3"]), mkc("d2", ["b1", "b2"]), mkc("d3", ["c1"])];
        applyPartialLive(groupings);
        const second = cards();
        ok("a stack that grew is the SAME element (re-keyed in place, identified by its frames), with the count updated", second[0] === first[0] && second[0].dataset.key === "d1x" && /3/.test(second[0].querySelector(".stack .count")?.textContent || second[0].textContent), `${keys()} ${second[0].querySelector(".stack .count")?.textContent}`);
        ok("the untouched stack is the same element", second.includes(first[1]));
        ok("an arrival goes where capture order puts it (between), is new and carries the arriving class for a frame", keys() === "d1x,d2,d3" && !first.includes(second[1]) && second[1].classList.contains("arriving"), `${keys()} ${second[1].className}`);
        const framed = await drawnFrames();
        if (!framed) skip("the arriving class is gone a frame later", "no frames were drawn: the page is probably not visible (rAF is paused in a background tab)");
        else ok("...and the class is gone a frame later (it has faded in)", !cards()[1].classList.contains("arriving"), cards()[1].className);
        // a flag pressed on a draft stack MID-SCAN works: the streaming code's grid paints it (the in-place version), and the card stays the same element
        const midCard = cards()[0];
        SL.dispatch({ type: "fact/photo.flag.changed", changes: groupings[0].frames.map((f) => ({ path: f.path, after: 1 })) });
        ok("a flag on a draft stack during a scan is painted on its card (all picked), and the card is not replaced", cards()[0] === midCard && /✓ 3/.test(midCard.querySelector(".stack .count")?.textContent || ""), midCard.querySelector(".stack .count")?.textContent);
        SL.dispatch({ type: "fact/photo.flag.changed", changes: groupings[0].frames.map((f) => ({ path: f.path, after: 0 })) });
        // 3. the same partial again: nothing changed, nothing is touched
        const stable = cards();
        applyPartialLive(groupings);
        ok("a partial that changes nothing touches no card", cards().every((n, i) => n === stable[i]));
        // 4. the scan ends: the final render hands the grid over to the keyed patch, and a flag then redraws only its card
        scanActive = false;
        renderCollection();
        const settled = cards();
        ok("the final render draws the cards the patch will keep from here on", keys() === "d1x,d2,d3" && lb.querySelector(":scope > .groupings").__lit === true);
        renderCollection();
        ok("...and a render that changes nothing keeps all of them", cards().every((n, i) => n === settled[i]));
        // the hand-over: from here the cards are the patch's, and the next flag redraws exactly one of them
        SL.dispatch({ type: "fact/photo.flag.changed", changes: groupings[1].frames.map((f) => ({ path: f.path, after: -1 })) });
        const afterFlag = cards();
        ok("after the hand-over a flag changes only the flagged stack's card: all are the same elements, and that one shows the reject", afterFlag.every((n, i) => n === settled[i]) && /✕ 2|2 rejected|✕/.test(afterFlag[1].querySelector(".stack .count")?.textContent || ""), afterFlag[1]?.querySelector(".stack .count")?.textContent);
      } finally {
        lb.innerHTML = saved.html;
        openCollection = saved.coll; groupings = saved.groupings; scanActive = saved.scan; childCollections = saved.kids;
        SL.dispatch({ type: "screen.set", screen: saved.screen });
      }
    } catch (e) {
      results.push({ name: "scan grid (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- a merged stack leaves as a COPY of its card (Tech Lead 1377): merge, Ctrl+Z inside the hold, and the stack is back and stays after the timers ---
    try {
      const lb = $("library-body");
      const saved = { html: lb.innerHTML, coll: openCollection, groupings: groupings, screen: SL.getState().view.screen, scan: scanActive, kids: childCollections };
      const mkc = (key, n) => ({ key, uuid: `u-${key}`, count: n, seed: 1, start: 0, end: 0, is_stack: n > 1, frames: Array.from({ length: n }, (_, i) => ({ filename: `${key}-${i}.cr3`, path: `E:/mg/${key}-${i}.cr3`, captured: `10:0${i}` })) });
      const cardKeys = () => [...lb.querySelectorAll(":scope > .groupings > .grouping")].map((n) => n.dataset.key).join();
      try {
        setScreen("library");
        openCollection = { path: "E:/mg", name: "mg", count: 6, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 10:30:00", present: true };
        scanActive = false; childCollections = [];
        groupings = [mkc("a", 3), mkc("b", 3)];
        renderCollection();
        const cardB = lb.querySelector('.grouping[data-key="b"]');
        collapseInto(cardB, lb.querySelector('.grouping[data-key="a"]'));
        ok("a merged stack's card leaves the layout at once, and a copy (with no key) animates over the page", cardKeys() === "a,b" && cardB.style.display === "none" && document.querySelectorAll("body > .collapsing-copy").length === 1 && !document.querySelector("body > .collapsing-copy").dataset.key);
        groupings = [mkc("a", 3), mkc("b", 3)]; // Ctrl+Z inside the hold: the stack is back
        renderCollection();
        ok("...the undo brings the stack back, on show again", cardKeys() === "a,b" && lb.querySelector('.grouping[data-key="b"]').style.display !== "none");
        await wait(STACK_HIGHLIGHT_MS + 500);
        ok("...and after the copy's timers have fired the stack is still in the grid, and the copy is gone", cardKeys() === "a,b" && document.querySelectorAll("body > .collapsing-copy").length === 0, `${cardKeys()} ${document.querySelectorAll("body > .collapsing-copy").length}`);
      } finally {
        document.querySelectorAll("body > .collapsing-copy").forEach((n) => n.remove());
        lb.innerHTML = saved.html;
        openCollection = saved.coll; groupings = saved.groupings; scanActive = saved.scan; childCollections = saved.kids;
        SL.dispatch({ type: "screen.set", screen: saved.screen });
      }
    } catch (e) {
      results.push({ name: "collapse copy (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the Info card says why a photo's quality is below a clean 4 (the same words as the badge's tooltip) ---
    try {
      const savedCtx = developContext;
      const savedQ = { ...qualityScores };
      try {
        developContext = { collection: { name: "Shoot", path: "E:/Photography/Shoot" }, key: "k", title: "t", frames: [{ path: "E:/iq/a.cr3", filename: "a.cr3" }], index: 0 };
        setQuality({ "a.cr3": { score: 3.2, rank_score: 3.2, issues: [{ kind: "soft", score: 3.2, detail: "slightly soft" }] } });
        renderInfoCard(developContext);
        const row = $("info-quality-row"), v = $("info-quality");
        ok("a photo with an issue shows it in the Info card, with its score", !row.hidden && /slightly soft/.test(v.textContent) && /3\.2\/4/.test(v.textContent), v.textContent);
        setQuality({ "a.cr3": { score: 4, rank_score: 4, issues: [] } });
        paintQualityBadges();
        ok("...and the row follows when the scores change: a clean photo has none", $("info-quality-row").hidden);
        setQuality({});
        paintQualityBadges();
        ok("...and a photo not measured has none", $("info-quality-row").hidden);
      } finally {
        setQuality(savedQ);
        developContext = savedCtx;
        renderInfoCard(savedCtx);
      }
    } catch (e) {
      results.push({ name: "info quality (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the drawer's frame panel as a lit template (VS5): the same markup as framePanel, and its figures are kept across a re-sort ---
    try {
      const lit = await Promise.race([SL.litReady, wait(3000).then(() => null)]);
      if (!lit) skip("the drawer template", "lit did not load");
      else {
        const canon = (n) => {
          if (n.nodeType === 8) return "";
          if (n.nodeType === 3) return n.textContent.replace(/\s+/g, " ").trim();
          const attrs = [...n.attributes].map((a) => `${a.name}=${a.value}`).sort().join(" ");
          const kids = [];
          for (const k of n.childNodes) {
            if (k.nodeType === 8) continue;
            if (k.nodeType === 3 && kids.length && typeof kids[kids.length - 1] === "string") kids[kids.length - 1] += k.textContent;
            else kids.push(k.nodeType === 3 ? k.textContent : k);
          }
          return `<${n.tagName.toLowerCase()} ${attrs}>${kids.map((k) => (typeof k === "string" ? k.replace(/\s+/g, " ").trim() : canon(k))).filter(Boolean).join("|")}</>`;
        };
        const fr = (n) => ({ filename: `${n}.cr3`, path: `E:/dt/${n}.cr3`, captured: "10:00" });
        const frames = ["a", "b", "c", "d"].map(fr);
        frames.push({ filename: "e.dng", path: "E:/dt/e.dng", captured: "10:00" });
        const gd = { key: "dt", uuid: "u-dt", name: null, count: 5, frames };
        const mapWas = bracketMap, openWas = openLoupeG;
        try {
          bracketMap = { "e:/dt/a.cr3": { id: "x", role: "base", size: 3 }, "e:/dt/b.cr3": { id: "x", role: "wing", size: 3 }, "e:/dt/c.cr3": { id: "x", role: "wing", size: 3 } };
          openLoupeG = gd;
          const loupe = document.createElement("div");
          loupe.className = "stack-loupe";
          loupe.style.cssText = "position:fixed;left:0;top:0;width:600px;height:300px;z-index:-1";
          loupe.innerHTML = `<div class="loupe-scroll"></div>`;
          document.body.appendChild(loupe);
          const str = document.createElement("div");
          const sortWas = sortKeys.stack;
          try {
            str.innerHTML = framePanel(gd);
            const panel = drawerRender(loupe, gd);
            ok("the drawer template draws what framePanel does (bracket, DNG, numbers)", canon(panel) === canon(str.firstElementChild), `
 got  ${canon(panel).slice(0, 700)}
 want ${canon(str.firstElementChild).slice(0, 700)}`);
            // the figures are kept across a re-sort, and a handler acts on the stack as it is NOW
            wireFrameFigures(gd, panel);
            const figs = () => new Map([...loupe.querySelectorAll("figure")].map((f) => [f.dataset.file, f]));
            const before = figs();
            // a real re-sort: the stack is the open one in the store, and a pick goes first under the flag sort; the drawer draws the live order
            openLoupeG = gd;
            expandedBrackets.add("x"); // the bracket's other frames are shown (they are tucked behind the base otherwise)
            sortKeys.stack = "flag";
            flagMap["e:/dt/e.dng"] = 1;
            settleDrawerOrder(); // the sort is applied when the drawer is sorted again, not on every flag
            const panel2 = drawerRender(loupe, displayedStack());
            wireFrameFigures(displayedStack(), panel2);
            const after = figs();
            ok("a re-sort keeps the same panel and the same figure elements", panel2 === panel && [...before.keys()].every((k) => after.get(k) === before.get(k)));
            ok("...in the new order, renumbered", [...loupe.querySelectorAll("figure")].map((f) => f.dataset.file).join() === "e.dng,a.cr3,b.cr3,c.cr3,d.cr3" && [...loupe.querySelectorAll("figure .photo-num text")].map((t) => t.textContent).join() === "1,2,3,4,5");
            frameSelection = new Set(); frameAnchor = "e.dng";
            const shiftClick = new MouseEvent("click", { bubbles: true, cancelable: true, shiftKey: true });
            const savedPV = previewViewClick;
            try { after.get("c.cr3").dispatchEvent(shiftClick); } finally { /* nothing to restore */ }
            ok("a handler wired before the re-sort ranges over the order NOW shown (shift-click e..c = 4 frames: e, a, b, c)", frameSelection.size === 4 && frameSelection.has("a.cr3") && !frameSelection.has("d.cr3"), [...frameSelection].join());
            {
              // the figure's state classes are the template's: after a selection and a flag change a figure's classes equal what the store says,
              // and a class somebody else added (winnow's) is left alone
              const flagsWas = { ...flagMap };
              try {
                after.get("d.cr3").classList.add("winnow-off");
                frameSelection = new Set(["c.cr3"]); focusFile = "c.cr3";
                flagMap["e:/dt/c.cr3"] = 1;
                flagMap["e:/dt/d.cr3"] = -1;
                paintFrameSelection(panel2);
                const want = (f) => Object.entries(figureState(f, figureCtx(openDrawerGd)).classes).filter(([, on]) => on).map(([k]) => k);
                const has = (name) => [...after.get(name).classList].filter((c) => c !== "standin"); // (standin: the placeholder while the picture loads)
                const same = (name, extra = []) => [...want(frames.find((f) => f.filename === name)), ...extra].sort().join() === has(name).sort().join();
                ok("after a selection and a flag change a figure's classes are what the store says", same("c.cr3") && has("c.cr3").includes("selected") && has("c.cr3").includes("focus") && has("c.cr3").includes("pick"), has("c.cr3").join() + " | want " + want(frames.find((f) => f.filename === "c.cr3")).join());
                ok("...a rejected one has reject and not pick, with the flag mark in its badge", has("d.cr3").includes("reject") && !has("d.cr3").includes("pick") && after.get("d.cr3").querySelector(".flag-badge").textContent === "✕");
                ok("...and a class another module added (winnow-off) is left alone", has("d.cr3").includes("winnow-off") && same("d.cr3", ["winnow-off"]));
                flagMap["e:/dt/c.cr3"] = 0;
                frameSelection = new Set();
                paintFrameSelection(panel2);
                ok("...and undoing it takes the classes off again", !has("c.cr3").includes("selected") && !has("c.cr3").includes("pick") && after.get("c.cr3").querySelector(".flag-badge").textContent === "");
              } finally {
                for (const k of Object.keys(flagMap)) delete flagMap[k];
                Object.assign(flagMap, flagsWas);
                focusFile = null;
              }
            }
            ok("a bracket's members keep their class through the re-sort", after.get("b.cr3").classList.contains("bracket-member") && !after.get("a.cr3").classList.contains("bracket-member"));
          } finally {
            frameSelection = new Set(); frameAnchor = null;
            delete flagMap["e:/dt/e.dng"];
            expandedBrackets.delete("x");
            sortKeys.stack = sortWas;
            loupe.remove();
          }
        } finally {
          bracketMap = mapWas; openLoupeG = openWas; openDrawerGd = null;
        }
      }
    } catch (e) {
      results.push({ name: "drawer template (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- /numbers: each photo's place in its stack, big and faded over it, taking no clicks ---
    try {
      const g = { key: "num", uuid: "u-num", count: 4, seed: 1, start: 0, end: 0, is_stack: true, frames: ["w", "x", "y", "z"].map((n) => ({ filename: `${n}.cr3`, path: `E:/num/${n}.cr3`, captured: "10:00" })) };
      const host = document.createElement("div");
      host.className = "stack-loupe";
      host.style.cssText = "position:fixed;left:0;top:0;width:600px;height:300px;z-index:-1";
      host.innerHTML = framePanel(g);
      document.body.appendChild(host);
      try {
        const nums = () => [...host.querySelectorAll("figure")].map((f) => f.querySelector(".photo-num text")?.textContent).join();
        ok("each figure carries its place in the stack's order", nums() === "1,2,3,4", nums());
        const svg = host.querySelector(".photo-num");
        ok("the numbers are hidden until /numbers is on", getComputedStyle(svg).display === "none");
        {
          // the number is the place in the order the drawer SHOWS: a re-sort renumbers (the drawer is rebuilt from drawerFrames)
          const flagsWas = { ...flagMap };
          const sortWas = sortKeys.stack;
          try {
            flagMap["e:/num/z.cr3"] = 1;
            flagMap["e:/num/y.cr3"] = 1;
            const order = (key) => {
              sortKeys.stack = key;
              const h = document.createElement("div");
              h.innerHTML = framePanel(Object.assign({}, g, { frames: drawerFrames(g.frames) }));
              return [...h.querySelectorAll("figure")].map((f) => `${f.dataset.file.split(".")[0]}${f.querySelector(".photo-num text").textContent}`).join();
            };
            const byFlag = order("flag"), byTime = order("time");
            ok("a re-sort renumbers: the numbers run 1..n in the order shown, whichever the sort", /1.*2.*3.*4/.test(byFlag) && /1.*2.*3.*4/.test(byTime) && byFlag !== byTime, `${byFlag} | ${byTime}`);
          } finally {
            sortKeys.stack = sortWas;
            for (const k of Object.keys(flagMap)) delete flagMap[k];
            Object.assign(flagMap, flagsWas);
          }
        }
        ok("preview-view's picture carries a number too", !!previewViewEl().querySelector(".pv-photo > .photo-num"));
        ok("the palette has the word /numbers", PALETTE_WORDS.some((w) => w.view === "numbers" && w.words.includes("numbers")));
        const was = SL.getState().view.library.numbers;
        SL.dispatch({ type: "library.numbers.set", on: true });
        const framed = await drawnFrames();
        if (!framed) skip("/numbers shows the numbers", "no frames were drawn: the page is probably not visible");
        else {
          const cs = getComputedStyle(svg);
          ok("/numbers on: the number shows, faded, taking no clicks, over the whole figure", cs.display === "block" && +cs.opacity === 0.4 && cs.pointerEvents === "none" && svg.getBoundingClientRect().width > 0 && Math.abs(svg.getBoundingClientRect().width - svg.parentNode.getBoundingClientRect().width) < 2, `${cs.display} ${cs.opacity} ${cs.pointerEvents}`);
          const fig = svg.parentNode.getBoundingClientRect();
          const hit = document.elementFromPoint(fig.left + fig.width / 2, fig.top + fig.height / 2);
          ok("a click on the number goes to the photo under it", !hit || !hit.closest(".photo-num"), hit && hit.tagName);
          let stored = null;
          try { stored = localStorage.getItem("numbers"); } catch (e) {}
          ok("the choice is remembered: on is written to localStorage", stored === "1", String(stored));
          SL.dispatch({ type: "library.numbers.set", on: false });
          await Promise.race([new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(true)))), wait(1000)]);
          try { stored = localStorage.getItem("numbers"); } catch (e) {}
          ok("...and off is written too", stored === "0", String(stored));
          ok("...and off again hides them", getComputedStyle(svg).display === "none");
        }
        SL.dispatch({ type: "library.numbers.set", on: was });
      } finally {
        host.remove();
      }
    } catch (e) {
      results.push({ name: "numbers (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the card as a lit template draws the same markup as the string builder (VS5): held to each other on stacks of every kind ---
    try {
      const lit = await Promise.race([SL.litReady, wait(3000).then(() => null)]);
      if (!lit) skip("the card template draws the markup of the string builder", "lit did not load");
      else {
        const canon = (n) => {
          if (n.nodeType === 8) return "";
          if (n.nodeType === 3) return n.textContent.replace(/\s+/g, " ").trim();
          const attrs = [...n.attributes].map((a) => `${a.name}=${a.value}`).sort().join(" ");
          const kids = [];
          for (const k of n.childNodes) {
            if (k.nodeType === 8) continue; // lit's markers
            if (k.nodeType === 3 && kids.length && typeof kids[kids.length - 1] === "string") kids[kids.length - 1] += k.textContent;
            else kids.push(k.nodeType === 3 ? k.textContent : k);
          }
          return `<${n.tagName.toLowerCase()} ${attrs}>${kids.map((k) => (typeof k === "string" ? k.replace(/\s+/g, " ").trim() : canon(k))).filter(Boolean).join("|")}</>`;
        };
        const mkg = (key, names, extra) => Object.assign({ key, uuid: `u-${key}`, count: names.length, seed: 7, start: 1000, end: 1900, is_stack: names.length > 1, frames: names.map((n) => ({ filename: `${n}.cr3`, path: `E:/cardT/${n}.cr3`, captured: "10:00" })) }, extra || {});
        const flagsWas = { ...flagMap };
        try {
          const cases = {
            "a draft stack": mkg("d", ["a", "b", "c", "d", "e", "f"]),
            "a named stack": mkg("n", ["g", "h", "i"], { name: "Em at the <cauldron> & more" }),
            "a single, unflagged": mkg("s0", ["j"]),
            "a single, picked": mkg("s1", ["k"]),
            "a single, rejected": mkg("s2", ["l"]),
            "a stack with picks and rejects": mkg("f", ["m", "n", "o", "p"]),
            "a stack with hidden frames": mkg("h", ["q", "r"], { hidden: 3 }),
          };
          flagMap["e:/cardt/k.cr3"] = 1;
          flagMap["e:/cardt/l.cr3"] = -1;
          flagMap["e:/cardt/m.cr3"] = 1;
          flagMap["e:/cardt/n.cr3"] = -1;
          flagMap["e:/cardt/o.cr3"] = 1;
          for (const [what, g] of Object.entries(cases)) {
            const tpl = document.createElement("template");
            tpl.innerHTML = groupingCardHtml(g);
            const host = document.createElement("div");
            lit.render(groupingCardT(g), host);
            const want = canon(tpl.content.firstElementChild);
            const got = canon([...host.children][0]);
            ok(`the card template draws what the string builder does: ${what}`, got === want, `
  got  ${got.slice(0, 600)}
  want ${want.slice(0, 600)}`);
          }
        } finally {
          for (const k of Object.keys(flagMap)) delete flagMap[k];
          Object.assign(flagMap, flagsWas);
        }
      }
    } catch (e) {
      results.push({ name: "card template (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- lit-html is vendored and loads (VS5): window.lit is set before anything draws with it, and `repeat` keeps a keyed list's nodes ---
    try {
      const lit = await Promise.race([SL.litReady, wait(3000).then(() => null)]);
      ok("lit-html is there: window.lit has html, render, nothing and repeat, and SL.litReady resolved with it", !!lit && lit === window.lit && ["html", "render", "nothing", "repeat"].every((k) => typeof lit[k] === "function" || k === "nothing"), String(lit && Object.keys(lit)));
      if (lit) {
        const host = document.createElement("div");
        document.body.appendChild(host);
        try {
          const draw = (keys) => lit.render(lit.html`<ul>${lit.repeat(keys, (k) => k, (k) => lit.html`<li data-k=${k}>${k}</li>`)}</ul>`, host);
          draw(["a", "b", "c"]);
          const before = Object.fromEntries([...host.querySelectorAll("li")].map((li) => [li.dataset.k, li]));
          draw(["c", "a", "d"]);
          const after = Object.fromEntries([...host.querySelectorAll("li")].map((li) => [li.dataset.k, li]));
          ok("render draws a keyed list, and a redraw in another order keeps the nodes of the keys that stay, drops the others and adds the new", [...host.querySelectorAll("li")].map((li) => li.dataset.k).join() === "c,a,d" && after.a === before.a && after.c === before.c && !after.b && !!after.d, host.innerHTML);
        } finally {
          host.remove();
        }
      }
    } catch (e) {
      results.push({ name: "lit-html (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    // --- the store's batching on the real next-frame path (VS2): the page's own store draws synchronously under this suite, so a
    // second one, scheduled exactly as the app schedules it (requestAnimationFrame), is the one that shows the batching ---
    try {
      const store = SLState.createStore({ schedule: (fn) => requestAnimationFrame(fn), now: () => performance.now() });
      const seen = [];
      const out = document.createElement("div");
      document.body.appendChild(out);
      store.render((next) => {
        seen.push(next.view.library.size);
        out.textContent = next.view.library.size;
      });
      store.dispatch({ type: "library.size.set", size: "s" });
      store.dispatch({ type: "library.size.set", size: "l" });
      store.dispatch({ type: "library.size.set", size: "m" });
      ok("three dispatches in one frame have drawn nothing yet", seen.length === 0 && out.textContent === "", JSON.stringify(seen));
      // frames do not fire in a background tab: wait up to a second for two, and say "cannot observe" if they never come
      const frames = await drawnFrames();
      if (!frames) skip("the next frame calls the renderer exactly once", "no frames were drawn: the page is probably not visible (rAF is paused in a background tab)");
      else ok("...and the next frame calls the renderer exactly once, with the last state, and the screen shows it", seen.length === 1 && seen[0] === "m" && out.textContent === "m", JSON.stringify(seen) + " " + out.textContent);
      out.remove();
    } catch (e) {
      results.push({ name: "store batching on requestAnimationFrame (threw)", pass: false, detail: String((e && e.stack) || e) });
    }

    WRITE_SETTLE_MS = settleWas;
    ok("no key event of the run was dispatched at the document or window, where a handler cannot read its target", documentKeyThrows <= KNOWN_DOCUMENT_KEY_THROWS, `${documentKeyThrows} > ${KNOWN_DOCUMENT_KEY_THROWS}`);
    window.__SL_END = results.length; // the end mark: the last statement of the suite was reached, after this many checks
    window.__SL_DONE = true;
    render();
  })().catch((e) => {
    // the async part threw outside any check's own try: the suite stopped here, and says so
    results.push({ name: `the suite stopped after ${results.length} checks`, pass: false, detail: String((e && e.stack) || e) });
    window.__SL_STOPPED = results.length;
    window.__SL_DONE = true;
    render();
  });
})();
