// The zoom percentage (#624), shared by full-view and Develop so the two read the same and behave the same.
//
// The number is the zoom as JW reads it: percent of full resolution, 100 meaning one device pixel per photosite of the oriented,
// cropped picture. The badge that shows it is on for a while after the zoom changes (a zoom, a resize, a new photo; never a pan),
// stays on while the mouse is in its quadrant, and counts the time again from the moment the mouse leaves. What draws it differs
// (full-view has a label in the page; Develop's photo is a native window, so its badge is drawn by the display shader); this file
// only decides the number and when the badge is on.

/// Percent of full resolution for a picture `shownDevicePx` device pixels wide whose full-resolution width is `fullPx` photosites.
/// Whole percents; one decimal below 10. "" when either is not known.
function zoomPercent(shownDevicePx, fullPx) {
  if (!(shownDevicePx > 0) || !(fullPx > 0)) return "";
  const p = (shownDevicePx / fullPx) * 100;
  return p < 10 ? `${p.toFixed(1)}%` : `${Math.round(p)}%`;
}

/// How long the badge stays after a change, in ms (a test shortens it by passing its own `ms`).
const ZOOM_PCT_MS = 8000;

/// The on/off logic of one badge. `setOn(bool)` shows or hides it, `hasText()` says whether there is a number to hold on, `ms()` is how
/// long it stays. `show()` turns it on and starts the count (none while the mouse is held in the quadrant); `hover(inside)` holds it on
/// while the mouse is inside and starts the count again when it leaves; `reset()` forgets the hold and the count (the badge is gone).
function makeZoomBadge({ setOn, hasText = () => true, ms = () => ZOOM_PCT_MS }) {
  let timer = null;
  let held = false;
  const show = () => {
    setOn(true);
    clearTimeout(timer);
    timer = held ? null : setTimeout(() => {
      timer = null;
      setOn(false);
    }, ms());
  };
  const hover = (inside) => {
    if (inside === held) return;
    held = inside;
    if (!hasText()) return;
    if (inside) {
      setOn(true);
      clearTimeout(timer);
      timer = null;
    } else {
      show(); // the time again from here
    }
  };
  const reset = () => {
    held = false;
    clearTimeout(timer);
    timer = null;
  };
  // The time is up now: what the timer would do when it runs. A check drives the badge with this instead of waiting out a real
  // timer (a wait raced the page's other work and failed one run in a few, #854). Nothing happens while the mouse holds it on.
  const fire = () => {
    if (timer === null) return;
    clearTimeout(timer);
    timer = null;
    setOn(false);
  };
  return { show, hover, reset, fire, held: () => held, timerRunning: () => timer !== null };
}
