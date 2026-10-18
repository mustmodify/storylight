// The view-state baseline (VS0, docs/design/view-state.md section 5): how long the Library takes to respond today, on a
// collection of the size of Witchy Photo Shoot with Jo (1,797 photos in 156 stacks), so every later step has a number to be
// compared with.
//
// It runs in place of checks.js (`node tools/ui-smoke/build.js <out.html> --baseline`), in real time and not in the virtual
// time the suite uses, because the numbers are durations. The page it makes is the real ui/*.js over the stub bus: the cost of
// the UI itself (renderers, handlers, layout), not of the catalog. Results are written as JSON into #baseline-out.
//
//   chrome --headless=new --disable-gpu --timeout=40000 --dump-dom file:///<out.html>
(function () {
  const out = { cases: {}, notes: [] };
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const frame = () => new Promise((r) => requestAnimationFrame(() => r(performance.now())));
  const median = (a) => a.slice().sort((x, y) => x - y)[Math.floor(a.length / 2)];
  const round = (n) => Math.round(n * 100) / 100;

  // Long animation frames (#762 is not built): count and worst duration, per case.
  let loaf = [];
  let loafOk = false;
  try {
    new PerformanceObserver((list) => loaf.push(...list.getEntries())).observe({ type: "long-animation-frame", buffered: false });
    loafOk = true;
  } catch (_) {}
  const takeLoaf = async () => {
    await wait(120); // entries are delivered after the frame
    const got = loaf;
    loaf = [];
    setTimeout(show, 0);
    return loafOk ? { count: got.length, worst_ms: got.length ? round(Math.max(...got.map((e) => e.duration))) : 0 } : { count: null, worst_ms: null };
  };

  // Frame gaps over a window: the worst time between two frames.
  const watchFrames = () => {
    let last = performance.now();
    let worst = 0;
    let frames = 0;
    let stop = false;
    (function tick(t) {
      worst = Math.max(worst, t - last);
      last = t;
      frames++;
      if (!stop) requestAnimationFrame(tick);
    })(last);
    return () => {
      stop = true;
      return { frames, worst_gap_ms: round(worst) };
    };
  };

  // 156 stacks, 1,797 photos: most stacks of 6 to 14, a few singles, the way a shoot is.
  const NSTACKS = 156;
  const NPHOTOS = 1797;
  const build = () => {
    const list = [];
    let made = 0;
    for (let s = 0; s < NSTACKS; s++) {
      const left = NSTACKS - s;
      const n = s === NSTACKS - 1 ? NPHOTOS - made : Math.max(1, Math.min(NPHOTOS - made - (left - 1), 6 + ((s * 7) % 9)));
      const key = `s${s}`;
      const frames = Array.from({ length: n }, (_, i) => {
        const f = `IMG_${String(s).padStart(3, "0")}_${String(i).padStart(2, "0")}.cr3`;
        return { filename: f, path: `E:/Witchy/${f}`, captured: `10:${String(Math.floor(s / 3)).padStart(2, "0")}:${String((s * 7 + i) % 60).padStart(2, "0")}` };
      });
      made += n;
      list.push({ key, uuid: `u-${key}`, count: n, seed: 1, start: s * 60, end: s * 60 + n, is_stack: s % 3 === 0, frames });
    }
    return list;
  };

  const press = (key) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  const flagPath = (p) => (window.pathKey ? window.pathKey(p) : p);

  const show = () => {
    let pre = document.getElementById("baseline-out");
    if (!pre) {
      pre = document.createElement("pre");
      pre.id = "baseline-out";
      document.body.appendChild(pre);
    }
    pre.textContent = JSON.stringify(out, null, 1);
  };
  window.addEventListener("error", (e) => {
    out.notes.push("window error: " + e.message);
    show();
  });
  (async () => {
    try {
      window.__SL_BUS_SILENT = { "photo.flag.set": true, "history.undo": true };
      SL.dispatch({ type: "screen.set", screen: "library" }); // the screen showing is the store's (VS3)
      openCollection = { path: "E:/Witchy", name: "Witchy Photo Shoot with Jo", count: NPHOTOS, total_bytes: 0, start: "2026:10:01 10:00:00", end: "2026:10:01 18:00:00", present: true };
      groupings = build();
      scanActive = false;
      childCollections = [];
      flagFilter = "all";
      out.size = { stacks: groupings.length, photos: groupings.reduce((n, g) => n + g.frames.length, 0) };
      libraryCrumbs(openCollection);
      renderCollection();
      await frame();
      await frame();
      out.size.cards_in_dom = document.querySelectorAll("#library-body .grouping").length;
      out.size.flags_set_before = Object.keys(flagMap).length;
      out.size.dom_nodes = document.querySelectorAll("*").length;
      await takeLoaf();

      // 1. one full renderCollection: from nothing (the grid emptied first: every card is made), and again with nothing changed (the cards
      // are kept by stack key since VS5, so this is the cost of finding that out)
      {
        const cold = [];
        for (let i = 0; i < 7; i++) {
          document.querySelector("#library-body .groupings")?.remove();
          const a = performance.now();
          renderCollection();
          cold.push(performance.now() - a);
          await frame();
        }
        out.cases.render_collection = { sync_ms_median: round(median(cold)), sync_ms_all: cold.map(round), loaf: await takeLoaf() };
        const t = [];
        for (let i = 0; i < 7; i++) {
          const a = performance.now();
          renderCollection();
          t.push(performance.now() - a);
          await frame();
        }
        out.cases.render_collection_unchanged = { sync_ms_median: round(median(t)), sync_ms_all: t.map(round), loaf: await takeLoaf() };
        // where an unchanged renderCollection spends its time (Tech Lead 1425): the same call with each phase wrapped in a timer (inclusive, so
        // a phase inside another is counted in both)
        {
          const names = ["noteThumbVersions", "removeLoupe", "visibleStacks", "headerMenuHtml", "childCollectionsHtml", "renderGridCards", "groupingCardT", "stackFlagCounts", "stackCardSheets", "stackSig", "tagGroupingFrames", "wireChildCollections", "mountCompactHeader"];
          const total = {}, orig = {};
          const wrap = (obj, n, label) => {
            orig[label] = obj[n];
            obj[n] = function () {
              const a0 = performance.now();
              try { return orig[label].apply(this, arguments); } finally { total[label] = (total[label] || 0) + performance.now() - a0; }
            };
          };
          for (const n of names) if (typeof window[n] === "function") wrap(window, n, n);
          const lit = await SL.litReady;
          wrap(lit, "render", "lit.render");
          const runs = 7;
          const whole = [];
          for (let i = 0; i < runs; i++) {
            const a0 = performance.now();
            renderCollection();
            whole.push(performance.now() - a0);
            await frame();
          }
          for (const n of names) if (orig[n]) window[n] = orig[n];
          lit.render = orig["lit.render"];
          const per = {};
          for (const k of Object.keys(total)) per[k] = round(total[k] / runs);
          out.cases.render_collection_unchanged_phases = { whole_ms_median: round(median(whole)), per_render_ms_inclusive: per, note: "timers add their own cost; calls to a phase from inside another count in both" };
        }
        // one stack changed (a flag on its photos, so its card's markup changes): one card is replaced
        const g = groupings[7];
        const one = [];
        for (let i = 0; i < 7; i++) {
          SL.dispatch({ type: "fact/photo.flag.changed", changes: g.frames.map((f) => ({ path: f.path, after: i % 2 ? 0 : 1 })) }, { silent: true });
          const a = performance.now();
          renderCollection();
          one.push(performance.now() - a);
          await frame();
        }
        out.cases.render_collection_one_stack_changed = { sync_ms_median: round(median(one)), sync_ms_all: one.map(round), loaf: await takeLoaf() };
      }

      // 2. a P press on one stack of the grid (level 1): the key to the card painted
      {
        const sync = [];
        const painted = [];
        for (let i = 0; i < 8; i++) {
          const g = groupings[10 + i];
          selectedGroupings.clear();
          selectedGroupings.add(g.key);
          const a = performance.now();
          press(i % 2 ? "u" : "p");
          sync.push(performance.now() - a);
          await frame();
          painted.push((await frame()) - a);
        }
        out.cases.p_press_grid = { sync_ms_median: round(median(sync)), to_second_frame_ms_median: round(median(painted)), loaf: await takeLoaf() };
        selectedGroupings.clear();
      }

      // 2b. what the harness itself costs (Tech Lead, 2026-10-11): a dispatch that changes nothing, measured the same way (call to
      // the second frame), and the time from the key to the END of the callback that drew the change
      if (window.SL) {
        let drawEnd = 0;
        SL.render(() => {
          drawEnd = performance.now();
        });
        const noop = [];
        for (let i = 0; i < 8; i++) {
          const a = performance.now();
          SL.dispatch({ type: "library.size.set", size: SL.getState().view.library.size });
          await frame();
          noop.push((await frame()) - a);
        }
        out.cases.noop_dispatch = { to_second_frame_ms_median: round(median(noop)), note: "nothing changed, so nothing is drawn: this is the harness's own floor" };
        const toEnd = [];
        for (let i = 0; i < 8; i++) {
          const g = groupings[50 + i];
          selectedGroupings.clear();
          selectedGroupings.add(g.key);
          const before = drawEnd;
          const a = performance.now();
          press(i % 2 ? "u" : "p");
          await new Promise((r) => {
            const tick = () => (drawEnd > before ? r() : requestAnimationFrame(tick));
            tick();
          });
          toEnd.push(drawEnd - a);
          await frame();
        }
        out.cases.p_press_grid_key_to_end_of_draw = { ms_median: round(median(toEnd)), ms_all: toEnd.map(round) };
        selectedGroupings.clear();
        await takeLoaf();
      }

      // 3. a burst of 20 P presses in 2 s on the grid (alternating stacks)
      {
        const stop = watchFrames();
        const sync = [];
        const t0 = performance.now();
        for (let i = 0; i < 20; i++) {
          const g = groupings[30 + (i % 10)];
          selectedGroupings.clear();
          selectedGroupings.add(g.key);
          const a = performance.now();
          press(i % 2 ? "u" : "p");
          sync.push(performance.now() - a);
          await wait(100);
        }
        const lastPaint = (await frame()) - t0;
        const f = stop();
        out.cases.p_burst_20_in_2s = {
          sync_ms_median: round(median(sync)),
          sync_ms_worst: round(Math.max(...sync)),
          draws_per_second: round(f.frames / ((performance.now() - t0) / 1000)),
          worst_frame_gap_ms: f.worst_gap_ms,
          last_paint_after_start_ms: round(lastPaint),
          loaf: await takeLoaf(),
        };
        selectedGroupings.clear();
      }

      // 4. a P press on the focused photo of an open stack (level 2), and the burst there
      {
        const g = groupings.find((x) => x.frames.length >= 10);
        expandStack(g, null);
        await wait(700);
        await frame();
        const files = g.frames.map((f) => f.filename);
        const sync = [];
        const painted = [];
        for (let i = 0; i < 8; i++) {
          focusFile = files[i];
          const a = performance.now();
          press(i % 2 ? "u" : "p");
          sync.push(performance.now() - a);
          await frame();
          painted.push((await frame()) - a);
        }
        out.cases.p_press_drawer = { sync_ms_median: round(median(sync)), to_second_frame_ms_median: round(median(painted)), loaf: await takeLoaf() };

        const stop = watchFrames();
        const bs = [];
        const t0 = performance.now();
        for (let i = 0; i < 20; i++) {
          focusFile = files[i % files.length];
          const a = performance.now();
          press(i % 2 ? "u" : "p");
          bs.push(performance.now() - a);
          await wait(100);
        }
        const lastPaint = (await frame()) - t0;
        const f = stop();
        out.cases.p_burst_20_in_2s_drawer = {
          sync_ms_median: round(median(bs)),
          sync_ms_worst: round(Math.max(...bs)),
          draws_per_second: round(f.frames / ((performance.now() - t0) / 1000)),
          worst_frame_gap_ms: f.worst_gap_ms,
          last_paint_after_start_ms: round(lastPaint),
          loaf: await takeLoaf(),
        };

        // 5. ten quick undos: ten flag facts 40 ms apart while the stack is open; the level and stack must still be right
        const wrong = [];
        let lastFactAt = 0;
        const stop2 = watchFrames();
        const ts = [];
        for (let i = 0; i < 10; i++) {
          const path = g.frames[i % g.frames.length].path;
          const a = performance.now();
          window.__SL_EMIT("bus://message", { topic: "photo.flag.changed", payload: { changes: [{ path, before: 1, after: 0 }] }, origin: "backend" });
          ts.push(performance.now() - a);
          lastFactAt = performance.now();
          if (openGrouping !== g.key || !document.querySelector(".stack-loupe:not(.leaving)")) wrong.push(i);
          await wait(40);
        }
        const last = (await frame()) - lastFactAt;
        const f2 = stop2();
        out.cases.undo_10_quick = {
          fact_handler_ms_median: round(median(ts)),
          fact_handler_ms_worst: round(Math.max(...ts)),
          time_to_last_correct_paint_after_last_fact_ms: round(last),
          worst_frame_gap_ms: f2.worst_gap_ms,
          level_and_stack_wrong_after: wrong,
          stack_still_open_at_end: openGrouping === g.key && !!document.querySelector(".stack-loupe:not(.leaving)"),
          loaf: await takeLoaf(),
        };
      }

      // 6. the same flag in preview-view (level 3)
      try {
        const g = openLoupeG || groupings[0];
        if (typeof previewViewOpen === "function") {
          focusFile = g.frames[0].filename;
          previewViewOpen(g.frames[0].path, g);
          await wait(300);
          await frame();
          const sync = [];
          const painted = [];
          for (let i = 0; i < 8; i++) {
            const a = performance.now();
            press(i % 2 ? "u" : "p");
            sync.push(performance.now() - a);
            await frame();
            painted.push((await frame()) - a);
          }
          out.cases.p_press_preview_view = { sync_ms_median: round(median(sync)), to_second_frame_ms_median: round(median(painted)), loaf: await takeLoaf() };
        } else out.notes.push("preview-view: no previewViewOpen entry point; not measured");
      } catch (e) {
        out.notes.push("preview-view not measured: " + String((e && e.message) || e));
      }
      // 7. a BIG stack (200 frames, made of the frames of several real stacks): Ctrl-click and P on one figure, each to the second frame (Tech
      // Lead 1455: a selection change draws the drawer's template again, so the biggest stack is the case that shows it)
      try {
        if (typeof closeLoupe === "function") closeLoupe();
        await wait(300);
        const frames200 = [];
        for (const x of groupings) {
          for (const f of x.frames) if (frames200.length < 200) frames200.push(f);
          if (frames200.length >= 200) break;
        }
        const big = Object.assign({}, groupings[0], { key: "big200", uuid: "u-big200", count: frames200.length, is_stack: true, frames: frames200 });
        expandStack(big, null);
        await wait(900);
        await frame();
        out.size.big_stack_figures = document.querySelectorAll(".stack-loupe figure").length;
        const figs = () => [...document.querySelectorAll(".stack-loupe figure")];
        const ctrl = [];
        const ctrlSync = [];
        for (let i = 0; i < 8; i++) {
          const fig = figs()[20 + i];
          const a = performance.now();
          fig.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey: true }));
          ctrlSync.push(performance.now() - a);
          await frame();
          ctrl.push((await frame()) - a);
        }
        out.cases.big_stack_ctrl_click = { frames: out.size.big_stack_figures, sync_ms_median: round(median(ctrlSync)), to_second_frame_ms_median: round(median(ctrl)), loaf: await takeLoaf() };
        const ps = [];
        const pSync = [];
        for (let i = 0; i < 8; i++) {
          focusFile = big.frames[40 + i].filename;
          const a = performance.now();
          press(i % 2 ? "u" : "p");
          pSync.push(performance.now() - a);
          await frame();
          ps.push((await frame()) - a);
        }
        out.cases.big_stack_p_press = { frames: out.size.big_stack_figures, sync_ms_median: round(median(pSync)), to_second_frame_ms_median: round(median(ps)), loaf: await takeLoaf() };
        if (typeof closeLoupe === "function") closeLoupe();
      } catch (e) {
        out.notes.push("big stack not measured: " + String((e && e.message) || e));
      }
    } catch (e) {
      out.error = String((e && e.stack) || e);
    }
    out.size.flags_set_at_end = Object.keys(flagMap).length;
    out.loaf_supported = loafOk;
    out.done = true;
    show();
    window.__baselineDone = true;
  })();
})();
