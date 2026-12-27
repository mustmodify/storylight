//! Is a background graphics job running (#1163)? The page is told when the first one starts and when the last one ends
//! (`gpu/background` `{busy, held}`; `held`: the fill has pictures waiting because someone is typing), so its key-to-paint line can say which keystrokes were struck during one (ui/key-paint.js).
//! Background means nobody is waiting at the screen for it: the render fill's draws and the deep denoise's tiles. It only tells; it holds nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static COUNT: Mutex<usize> = Mutex::new(0);
static HELD: AtomicBool = AtomicBool::new(false);

fn publish(busy: bool) {
    crate::bus_bridge::publish("gpu/background", serde_json::json!({ "busy": busy, "held": HELD.load(Ordering::Relaxed) }));
}

/// The fill holds its queue for typing, or no longer does. Said only when it changes.
pub fn held(yes: bool) {
    let n = COUNT.lock().unwrap_or_else(|e| e.into_inner());
    if HELD.swap(yes, Ordering::Relaxed) != yes {
        publish(*n > 0);
    }
}

/// One running job; dropped when it ends, however it ends.
pub struct Running<'a> {
    count: &'a Mutex<usize>,
    say: fn(bool),
}

/// The count changes and is said under one lock, so two jobs on two threads cannot send "idle" after "busy".
fn start<'a>(count: &'a Mutex<usize>, say: fn(bool)) -> Running<'a> {
    let mut n = count.lock().unwrap_or_else(|e| e.into_inner());
    *n += 1;
    if *n == 1 {
        say(true);
    }
    drop(n);
    Running { count, say }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut n = self.count.lock().unwrap_or_else(|e| e.into_inner());
        *n -= 1;
        if *n == 0 {
            (self.say)(false);
        }
    }
}

/// A background graphics job starts now; keep the answer until it ends.
pub fn running() -> Running<'static> {
    start(&COUNT, publish)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_hears_of_the_first_job_and_the_last_and_of_one_that_panics() {
        static SAID: Mutex<Vec<bool>> = Mutex::new(Vec::new());
        fn say(busy: bool) {
            SAID.lock().unwrap().push(busy);
        }
        let count = Mutex::new(0);
        let a = start(&count, say);
        let b = start(&count, say);
        drop(a);
        assert_eq!(*SAID.lock().unwrap(), [true], "still one running");
        drop(b);
        assert_eq!(*SAID.lock().unwrap(), [true, false]);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = start(&count, say);
            panic!("a draw that panics");
        }));
        assert_eq!(*SAID.lock().unwrap(), [true, false, true, false]);
    }
}
