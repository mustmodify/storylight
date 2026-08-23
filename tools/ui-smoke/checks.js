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
  const ok = (name, cond, detail) => results.push({ name, pass: !!cond, detail: cond ? "" : detail || "" });
  // A check that cannot be *observed* in this environment is neither a pass nor
  // a failure. Reporting it as either is a lie — green hides a real gap, red
  // cries wolf until people stop reading the output.
  const skip = (name, why) => results.push({ name, pass: true, skipped: true, detail: why });
  const near = (a, b, eps = 1e-6) => Math.abs(a - b) < eps;

  function section(name, fn) {
    try {
      fn();
    } catch (e) {
      results.push({ name: `${name} (threw)`, pass: false, detail: String((e && e.stack) || e) });
    }
  }

  // --- the panel built at all ------------------------------------------
  section("nav", () => {
    const nav = document.getElementById("dev-tabs");
    ok("nav renders six groups", nav && nav.children.length === 6, `got ${nav ? nav.children.length : "no nav"}`);
    const labels = [...nav.children].map((b) => b.textContent.trim());
    ok(
      "groups are Info/Color/Shape/Light/Detail/Other in JW's order",
      JSON.stringify(labels) === JSON.stringify(["Info", "Color", "Shape", "Light", "Detail", "Other"]),
      labels.join(",")
    );
    ok("every group has a dot", nav.querySelectorAll(".tab-dot").length === 6);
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
    ok("Info hides the group actions", document.getElementById("group-actions").hidden);
    setDevelopTab("light");
    ok("leaving Info shows the actions again", !document.getElementById("group-actions").hidden);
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

  // --- the remembered profile (#124) ------------------------------------
  section("profile", () => {
    noteProfile({ profile: "Camera", profiles: ["Camera", "Adobe Standard"], display_aspect: 1.5, full_width: 6000, full_height: 4000, edit: null });
    ok("no stored profile reads as null", developState.profile === null, String(developState.profile));
    noteProfile({ profile: "Adobe Standard", profiles: [], display_aspect: 1.5, edit: { profile: "Adobe Standard" } });
    ok("a stored profile is picked up", developState.profile === "Adobe Standard");
    noteProfile({ profile: "Camera", profiles: [], display_aspect: 1.5, edit: null });
    ok("opening a photo with no stored profile does not inherit the last one", developState.profile === null, String(developState.profile));

    applyDevelop(null);
    ok("a reset does not clear the profile", developState.profile === null);
    developState.profile = "Adobe Standard";
    applyDevelop({ exposure: 1 });
    ok("applying a stored edit leaves the profile alone", developState.profile === "Adobe Standard");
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
  // What the UI asks the backend to do when the user changes something. The
  // stub answers bus_request with null, so these look at the send, not a reply.
  const sent = (topic) =>
    window.__SL_CALLS.filter((c) => c.cmd === "bus_request" && c.args && c.args.topic === topic);

  section("flag request", () => {
    const n = sent("flag/set").length;
    applyGridFlag(1, []); // no selection → nothing sent
    ok("flagging nothing sends nothing", sent("flag/set").length === n);
  });

  // A fact from the backend, as the bridge delivers it.
  const fact = (topic, payload) => window.__SL_EMIT("bus://message", { topic, origin: "backend", payload });

  section("library facts", () => {
    const p = "e:/photography/2026/shoot/a.cr3";
    fact("flag/changed", { changes: [{ path: p, before: 0, after: 1 }], by: "x" });
    ok("flag/changed from anywhere (e.g. Claude) updates the flag map", flagOf(p) === 1, String(flagOf(p)));
    fact("flag/changed", { changes: [{ path: p, before: 1, after: 0 }], by: "y" });
    ok("...and a clear removes it", flagOf(p) === 0, String(flagOf(p)));

    const coll = { path: "E:/Photography/2026/Shoot", name: "Shoot", cover: null };
    collections.push(coll);
    fact("collection/cover", { collection: "e:\\photography\\2026\\shoot", cover: "E:/x.cr3" });
    ok("collection/cover updates the in-memory collection (path case/slash-insensitive)", coll.cover === "E:/x.cr3", String(coll.cover));
    collections.pop();
  });

  section("library undo", () => {
    const before = sent("history/undo").length;
    stepLibraryHistory(false);
    const u = sent("history/undo");
    ok("library Ctrl+Z asks for an undo of the LIBRARY history", u.length === before + 1 && u[u.length - 1].args.payload.scope === "library",
      u.length ? JSON.stringify(u[u.length - 1].args.payload) : "none");
    stepLibraryHistory(true);
    const r = sent("history/redo");
    ok("...and redo likewise", r.length && r[r.length - 1].args.payload.scope === "library");
  });

  section("develop history", () => {
    currentDevelopPath = "E:/Photography/2026/Shoot/a.cr3";
    switchDevelopHistory(currentDevelopPath);
    applyDevelop(null);
    const before = { ...developState };
    commitUndoSnapshot(before);
    developState.exposure = 0.8;
    sendGesture(); // what the next tick would do
    const reqs = sent("develop/set");
    const last = reqs[reqs.length - 1];
    ok("a gesture sends a develop/set request", !!last, "no develop/set sent");
    ok(
      "...carrying the state before and after the gesture",
      last && last.args.payload.before.exposure === before.exposure && last.args.payload.after.exposure === 0.8,
      last ? JSON.stringify({ b: last.args.payload.before.exposure, a: last.args.payload.after.exposure }) : ""
    );
    ok("...for this photo", last && last.args.payload.path === currentDevelopPath);
    const n = sent("develop/set").length;
    sendGesture();
    ok("sending again with no new gesture sends nothing", sent("develop/set").length === n);

    commitUndoSnapshot({ ...developState });
    commitUndoSnapshot({ ...developState, exposure: 99 });
    developState.contrast = 10;
    sendGesture();
    const g = sent("develop/set").pop();
    ok("two commits in one tick are one gesture, with the earliest before", g && g.args.payload.before.exposure === 0.8);

    undoDevelop();
    const u = sent("history/undo").pop();
    ok("Ctrl+Z in Develop asks for an undo of THIS photo", u && u.args.payload.image === currentDevelopPath, u ? JSON.stringify(u.args.payload) : "none");

    window.__SL_EMIT("bus://message", {
      topic: "develop/changed",
      origin: "backend",
      payload: { path: currentDevelopPath.replace(/\//g, "\\"), edit: { exposure: -1.25 } },
    });
    ok("develop/changed for this photo applies the edit", developState.exposure === -1.25, String(developState.exposure));
    window.__SL_EMIT("bus://message", {
      topic: "develop/changed",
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
      `${window.__SL_DONE ? "" : " (async checks still running…)"}\n\n` +
      results
        .map((r) => `${r.skipped ? "SKIP" : r.pass ? "PASS" : "FAIL"}  ${r.name}${r.detail ? "\n        " + r.detail : ""}`)
        .join("\n");
  }
  render();

  // --- the splash health gate (#136), which needs real frames ------------
  // The only asynchronous check here, because the thing being asserted IS
  // time: that the animation loop stops. `loading.js` keeps its state inside
  // an IIFE, so this watches the observable consequence instead — the frame
  // counter the stub installs — which is also the thing that actually matters.
  //
  // One page load can only test one branch: the gate decides on the FIRST
  // sample and never re-judges. This takes the branch worth proving, since the
  // healthy one is just "nothing changes".
  (async () => {
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    try {
      if (!document.getElementById("sl-loading")) {
        ok("splash gate: splash still up to test", false, "the splash was already removed");
      } else {
        const before = window.__SL_RAF;
        await wait(120);
        const animating = window.__SL_RAF - before;
        if (animating === 0) {
          // requestAnimationFrame does not fire in a background tab, so zero
          // frames means "cannot observe", not "broken". Asserting either way
          // here would make this check depend on whether the window happened to
          // be in front — which is exactly how a suite earns being ignored.
          skip(
            "splash gate",
            "no frames drawn at all — the page is probably not visible (rAF is paused in a background tab). Bring it to the front and reload."
          );
        } else {
          ok("the splash animates by default", true);

          // A sample below the 1.5 floor: the machine is genuinely tight.
          window.__SL_EMIT("health://tick", { score: 0.9, band: "orange" });
          await wait(60);                 // let the in-flight frame finish
          const mid = window.__SL_RAF;
          await wait(160);
          const after = window.__SL_RAF - mid;
          ok("a health sample below 1.5 stops the animation", after === 0, `${after} frames still drawn after the gate`);
          ok("...and the splash is still on screen, not removed", !!document.getElementById("sl-loading"));
        }
      }
    } catch (e) {
      results.push({ name: "splash gate (threw)", pass: false, detail: String((e && e.stack) || e) });
    }
    window.__SL_DONE = true;
    render();
  })();
})();
