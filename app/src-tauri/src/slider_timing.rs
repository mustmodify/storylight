//! How long a slider takes to show (#1170): from the control's move to the graphics card having finished the frame
//! that drew it. Nothing here waits for the card: the render thread registers a callback after it presents, and polls
//! without blocking while one is out. One log line per drag (`develop.slider.timing`), always on.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A drag is over once nothing has moved, or finished, for this long.
const QUIET: Duration = Duration::from_secs(1);
/// A frame that has not come back after this long is not coming: the drag is written without it (#1165).
const LOST: Duration = Duration::from_secs(30);

/// The page's account of the slider move an edit carries: how old the newest one was when sent, and the moves never sent.
#[derive(serde::Deserialize)]
pub struct Moved {
    pub age_ms: f32,
    pub skipped: u32,
    /// The pointer still holds the slider (a key or the wheel does not count): a slow card may draw this one smaller.
    #[serde(default)]
    pub held: bool,
}

struct Drag {
    id: u64,
    slider: String,
    ms: Vec<f32>,
    /// How far behind the newest move each finished frame's value was, in ms (0: it was the newest).
    behind: Vec<f32>,
    skipped: u32,
    most_on_card: u32,
    newest_input: Instant,
    last: Instant,
}

/// A frame on the card: what [`Timing::done`] needs when it finishes.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    drag: u64,
    input: Instant,
}

#[derive(Default)]
pub struct Timing {
    /// The newest move sent and not drawn yet.
    waiting: Option<Instant>,
    drag: Option<Drag>,
    drags: u64,
    on_card: u32,
}

impl Timing {
    /// A move of `slider` made at `input` was sent, `skipped` moves of it never having been. Answers the line of the
    /// drag before when this one is another slider's.
    pub fn sent(&mut self, slider: &str, input: Instant, skipped: u32, now: Instant) -> Option<serde_json::Value> {
        let over = self.drag.as_ref().is_some_and(|d| d.slider != slider || now.saturating_duration_since(d.last) >= QUIET);
        let line = if over { self.take() } else { None };
        if self.drag.is_none() {
            self.drags += 1;
            self.drag = Some(Drag { id: self.drags, slider: slider.to_string(), ms: Vec::new(), behind: Vec::new(), skipped: 0, most_on_card: 0, newest_input: input, last: now });
        }
        let replaced = self.waiting.replace(input).is_some();
        if let Some(d) = self.drag.as_mut() {
            d.skipped += skipped + u32::from(replaced);
            d.newest_input = input;
            d.last = now;
        }
        line
    }

    /// The render thread has presented a frame: the move it drew, if it drew one.
    pub fn drawn(&mut self) -> Option<Frame> {
        let input = self.waiting.take()?;
        let d = self.drag.as_mut()?;
        self.on_card += 1;
        d.most_on_card = d.most_on_card.max(self.on_card);
        Some(Frame { drag: d.id, input })
    }

    /// The card has finished `frame`.
    pub fn done(&mut self, frame: Frame, now: Instant) {
        self.on_card = self.on_card.saturating_sub(1);
        if let Some(d) = self.drag.as_mut().filter(|d| d.id == frame.drag) {
            d.ms.push(now.saturating_duration_since(frame.input).as_secs_f32() * 1000.0);
            d.behind.push(d.newest_input.saturating_duration_since(frame.input).as_secs_f32() * 1000.0);
            d.last = now;
        }
    }

    /// Frames presented and not yet finished.
    #[cfg(test)]
    pub fn on_card(&self) -> u32 {
        self.on_card
    }

    /// The drag's line, once it is over.
    pub fn flush(&mut self, now: Instant) -> Option<serde_json::Value> {
        let quiet = now.saturating_duration_since(self.drag.as_ref()?.last);
        if quiet >= LOST {
            self.on_card = 0;
        }
        if quiet < QUIET || self.on_card > 0 {
            return None;
        }
        self.take()
    }

    fn take(&mut self) -> Option<serde_json::Value> {
        let d = self.drag.take()?;
        self.waiting = None;
        let (mut ms, mut behind) = (d.ms, d.behind);
        if ms.is_empty() {
            return None;
        }
        ms.sort_by(f32::total_cmp);
        behind.sort_by(f32::total_cmp);
        let at = |v: &[f32], p: f32| ((v.len() - 1) as f32 * p).round() as usize;
        let pick = |v: &[f32], p: f32| v[at(v, p)].round();
        Some(serde_json::json!({
            "slider": d.slider, "frames": ms.len(), "p50": pick(&ms, 0.5), "p90": pick(&ms, 0.9), "worst": pick(&ms, 1.0),
            "skipped": d.skipped, "most_on_card": d.most_on_card, "behind_p50": pick(&behind, 0.5), "behind_worst": pick(&behind, 1.0),
        }))
    }
}

static TIMING: std::sync::LazyLock<Mutex<Timing>> = std::sync::LazyLock::new(Default::default);

fn timing() -> MutexGuard<'static, Timing> {
    TIMING.lock().unwrap_or_else(|e| e.into_inner())
}

fn write(line: Option<serde_json::Value>) {
    if let Some(line) = line {
        crate::applog::event(&crate::applog::Event::new("develop.slider.timing").extra(line));
    }
}

/// `set_params` carries a slider move: its age when the page sent it, and the moves never sent.
pub fn sent(slider: &str, age_ms: f32, skipped: u32) {
    let now = Instant::now();
    let input = now.checked_sub(Duration::from_secs_f32(age_ms.clamp(0.0, 60_000.0) / 1000.0)).unwrap_or(now);
    let line = timing().sent(slider, input, skipped, now);
    write(line);
}

/// What to call when the card has finished the frame just presented; None when it drew no slider move.
pub fn drawn() -> Option<Box<dyn FnOnce() + Send>> {
    let frame = timing().drawn()?;
    Some(Box::new(move || timing().done(frame, Instant::now())))
}

/// Write the line of a drag that is over (the health monitor's tick).
pub fn flush() {
    let line = timing().flush(Instant::now());
    write(line);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn a_drag_on_a_slow_card_says_how_long_and_how_far_behind() {
        let (mut t, t0) = (Timing::default(), Instant::now());
        assert!(t.sent("exposure", at(t0, 0), 0, at(t0, 2)).is_none());
        let first = t.drawn().expect("the move is drawn");
        assert!(t.drawn().is_none(), "a frame with no new move is not counted");
        t.sent("exposure", at(t0, 100), 3, at(t0, 101));
        t.sent("exposure", at(t0, 900), 0, at(t0, 901)); // replaces the waiting one: one more skipped
        t.done(first, at(t0, 1000));
        let second = t.drawn().expect("the newest is drawn");
        assert!(t.flush(at(t0, 1500)).is_none(), "a frame is still on the card");
        t.done(second, at(t0, 2000));
        assert!(t.flush(at(t0, 2500)).is_none(), "not quiet for long enough yet");
        let line = t.flush(at(t0, 3100)).expect("the drag is over");
        assert_eq!(line, serde_json::json!({ "slider": "exposure", "frames": 2, "p50": 1100.0, "p90": 1100.0, "worst": 1100.0, "skipped": 4, "most_on_card": 1, "behind_p50": 900.0, "behind_worst": 900.0 }));
        assert!(t.flush(at(t0, 9000)).is_none(), "written once");
    }

    #[test]
    fn another_slider_ends_the_drag_and_a_frame_that_never_returns_does_not_hold_it() {
        let (mut t, t0) = (Timing::default(), Instant::now());
        t.sent("exposure", t0, 0, t0);
        let a = t.drawn().unwrap();
        t.done(a, at(t0, 10));
        let line = t.sent("contrast", at(t0, 20), 0, at(t0, 20)).expect("the exposure drag");
        assert_eq!(line["slider"], "exposure");
        t.sent("contrast", at(t0, 30), 0, at(t0, 30));
        let b = t.drawn().unwrap();
        t.done(b, at(t0, 40));
        t.sent("contrast", at(t0, 50), 0, at(t0, 50));
        t.drawn().expect("one that never comes back");
        assert!(t.flush(at(t0, 5000)).is_none());
        assert_eq!(t.flush(at(t0, 40_000)).expect("written without it")["frames"], 1);
        assert_eq!(t.on_card(), 0);
    }
}
