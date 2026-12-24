// Hand scores (#710). The keys 0 to 4 score the photos P and X act on, `/rescore 1.24` scores them to a decimal, and
// `/rescore auto` clears the score back to the measured one. A hand score replaces BOTH of a photo's measured scores (the
// quality badge and the best-of-stack rank), so it orders the stack and can win the trophy by it; it shows on the badge
// with a pencil, at any value. The catalog keeps them (`photo.score.set`, undoable like a flag) and re-measuring never
// touches them. They are not in the Lightroom sidecar.

/// pathKey -> the score, 0 to 4.3 (no entry: the measured score stands).
const handScores = SL.scoreProxy; // data.photos[key].score in the store; this is the old object as a view over it

/// The most a hand score can be: the best-of-stack scale is 0 to 4, and a hand score may sit a little above it.
const HAND_SCORE_MAX = 4.3;

/// The number a keymap action scores, or null for any other action: score0 .. score4.
function scoreValueOf(act) {
  const m = /^score([0-4])$/.exec(act || "");
  return m ? Number(m[1]) : null;
}

const handScoreOf = (path) => handScores[pathKey(path)];

/// A frame's quality as the screen uses it: a hand score replaces both measured scores (and a frame that could not be
/// measured counts as measured once it has one). `hand` and `measured` say so for the badge's title.
function qualityOf(frame) {
  const q = qualityScores[frame.filename];
  const h = frame.path ? handScoreOf(frame.path) : undefined;
  if (h == null) return q;
  return {
    score: h,
    rank_score: h,
    hand: h,
    measured: q && typeof q.score === "number" ? { score: q.score, rank_score: q.rank_score } : null,
    issues: ((q && q.issues) || []).filter((i) => i.kind !== "unmeasured"),
  };
}

/// "1.24", "3", "0.5": a score as the badge and the log say it, two decimals at most.
function scoreText(n) {
  return String(Math.round(n * 100) / 100);
}

/// Read a folder's hand scores once (when a collection opens, or for a photo outside the open one).
/// `dir` is a collection's folder, or `{ photo }`: the folder of that photo (the backend finds it).
function loadScores(dir, here) {
  return invoke("library_scores", typeof dir === "string" ? { dir } : dir)
    .then((m) => {
      if (here && !here()) return;
      SL.dispatch({ type: "fact/scores.loaded", scores: m || {}, replace: !!here });
      repaintForScores(Object.keys(m || {}));
    })
    .catch(() => {});
}

function scoreSnapshot(paths) {
  return new Map(paths.map((p) => [pathKey(p), handScores[pathKey(p)]]));
}

/// The screen after some photos' scores changed: their stacks' covers, the open drawer's order and trophy, and the badges.
function repaintForScores(keys) {
  if (!openCollection || typeof repaintCovers !== "function") return;
  const set = new Set(keys.map((k) => pathKey(k)));
  const touched = groupings.filter((g) => g.frames.some((f) => set.has(pathKey(f.path))));
  if (touched.length) repaintCovers(touched);
  if (openLoupeG && openLoupeG.frames.some((f) => set.has(pathKey(f.path)))) reorderOpenDrawer();
  paintQualityBadges();
  paintTrophy();
}

/// Score (or clear, with null) these photos: painted at once, sent as one request, put back if it fails.
function sendScore(paths, score, what = "score set") {
  if (!paths.length) return;
  const scored = new Set(paths.map((p) => pathKey(p)));
  graceActedOn(groupings.filter((g) => g.frames.some((f) => scored.has(pathKey(f.path)))).map((g) => g.key)); // scoring another stack lets a held one move (#1105)
  const was = scoreSnapshot(paths);
  for (const p of paths) {
    if (score == null) delete handScores[pathKey(p)];
    else handScores[pathKey(p)] = score;
  }
  repaintForScores(paths);
  slog(`score ${score == null ? "clear" : scoreText(score)}: ${paths.length} photo${paths.length === 1 ? "" : "s"}`);
  Bus.request("photo.score.set", { paths, score }).catch((e) => {
    for (const [k, v] of was) {
      if (handScores[k] !== (score == null ? undefined : score)) continue; // a later press owns it now
      if (v === undefined) delete handScores[k];
      else handScores[k] = v;
    }
    repaintForScores(paths);
    slog(`${what} failed, scores put back: ${e}`, "error");
  });
}

/// What `/rescore` was given, as a score: a number from 0 to the top of the scale, `null` for "auto" (clear), or an
/// error message. A decimal point may open the number (".5").
function parseScoreWord(text) {
  const t = String(text == null ? "" : text).trim().toLowerCase();
  if (t === "auto") return { score: null };
  if (!/^(\d+\.?\d*|\.\d+)$/.test(t)) return { error: `a score is a number from 0 to ${HAND_SCORE_MAX}, or auto` };
  const n = Number(t);
  if (!(n >= 0 && n <= HAND_SCORE_MAX)) return { error: `a score is from 0 to ${HAND_SCORE_MAX}, not ${t}` };
  return { score: Math.round(n * 100) / 100 };
}

/// The drawer's targets: the frame selection, else the focused frame (what P and X act on).
function drawerScoreKey(act) {
  const value = scoreValueOf(act);
  if (value == null) return false;
  const paths = drawerLabelPaths();
  sendScore(paths, value);
  // Auto-advance follows the same setting as P and X (#701), and only for one photo.
  if (advanceOnFlag() && paths.length === 1) advanceAfterFlag();
  return true;
}

function gridScoreKey(act) {
  const value = scoreValueOf(act);
  if (value == null) return false;
  sendScore(gridLabelPaths(), value);
  return true;
}

// Every score change, whoever made it (this screen, Claude, an undo, a redo), arrives as one photo.score.changed fact.
if (window.Bus) window.Bus.on("photo.score.changed", (p) => {
  if (!p || !p.path) return;
  if (typeof p.score === "number") handScores[pathKey(p.path)] = p.score;
  else delete handScores[pathKey(p.path)];
  repaintForScores([p.path]);
});

// Develop: the keys act on the photo that is open.
window.addEventListener("keydown", (e) => {
  if (!onScreen("develop") || !currentDevelopPath) return;
  if (e.target.matches("input, textarea") || e.ctrlKey || e.metaKey || e.altKey) return;
  const value = scoreValueOf(keyAction(e));
  if (value == null) return;
  e.preventDefault();
  sendScore([currentDevelopPath], value, "score set in Develop");
});
