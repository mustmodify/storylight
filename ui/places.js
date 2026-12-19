// What the page knows about a location, learned from what the backend said (#1070 A3, Tech Lead 4596). The page never splits, joins or restyles a path: a reply that
// carries a photo or a folder carries its key (`path`), the platform's own form (`shown`) and its leaf (`name`; a photo row's `filename` is the same fact). A second
// location in the same object adds `<field>_shown` and `<field>_name`. This file only remembers them, by key, and hands them back. A key nobody described answers with
// the key itself, so a missed reply shows the key and never breaks a screen. tools/ui-smoke/place-scan.js keeps every slash rule out of the page, this file included.
(function () {
  const known = new Map(); // key -> { name, shown }
  const MAX_DEPTH = 7;

  function remember(key, name, shown) {
    if (typeof key !== "string" || !key) return;
    const had = known.get(key) || {};
    known.set(key, { name: typeof name === "string" && name ? name : had.name, shown: typeof shown === "string" && shown ? shown : had.shown });
  }

  function learn(v, depth = 0) {
    if (!v || typeof v !== "object" || depth > MAX_DEPTH) return;
    if (Array.isArray(v)) {
      for (const x of v) learn(x, depth + 1);
      return;
    }
    if (typeof v.path === "string") remember(v.path, v.name !== undefined && typeof v.shown === "string" ? v.name : v.filename, v.shown);
    for (const k of Object.keys(v)) {
      const x = v[k];
      if (k.endsWith("_shown") && typeof x === "string") {
        const base = k.slice(0, -"_shown".length);
        remember(v[base], v[base + "_name"], x);
      } else if (x && typeof x === "object") learn(x, depth + 1);
    }
  }

  window.Places = {
    learn,
    /// The leaf to show for a key.
    name(key) {
      const k = known.get(key);
      return (k && k.name) || String(key == null ? "" : key);
    },
    /// The platform's form for a key.
    shown(key) {
      const k = known.get(key);
      return (k && k.shown) || String(key == null ? "" : key);
    },
    has(key) {
      return known.has(key);
    },
    _clear() {
      known.clear();
    },
  };
})();
