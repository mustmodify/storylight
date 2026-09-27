//! One Storylight owns the catalog from its start to its end (#412).
//!
//! The single-instance plugin's mutex is released when the app begins to exit (its own `RunEvent::Exit` handler runs
//! before ours), so during the exit flush and the catalog backup, seconds on a big catalog, a relaunch found nothing held
//! and started a second copy: two sidecar drainers, two MCP pipe servers, two catalog writers, and a schema bump copying
//! `.pre-vN` from a database the first copy still had open. This is a named mutex of our own, taken in `main` and held
//! until the process ends, after the flush and the backup. A launch that finds it held waits for it for a while (the
//! exit is finishing), and starts only when it is free.

use std::time::Duration;

/// The lock could not be taken in the time given: another Storylight still holds it.
#[derive(Debug)]
pub struct Held;

/// What a launch that could not start tells the person (it would otherwise be a click and nothing).
pub const STILL_CLOSING: &str = "Storylight is still closing; try again in a moment.";

/// Say [`STILL_CLOSING`] in a native message box, and return when it is dismissed.
pub fn tell_still_closing() {
    #[cfg(windows)]
    {
        extern "system" {
            fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
        }
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        const MB_OK: u32 = 0;
        const MB_ICONINFORMATION: u32 = 0x40;
        unsafe { MessageBoxW(0, wide(STILL_CLOSING).as_ptr(), wide("Storylight").as_ptr(), MB_OK | MB_ICONINFORMATION) };
    }
}

/// The lock, held until it is dropped or the process ends.
pub struct ProcessLock {
    #[cfg(windows)]
    handle: isize,
}

#[cfg(windows)]
mod sys {
    extern "system" {
        pub fn CreateMutexW(attrs: *const core::ffi::c_void, initial_owner: i32, name: *const u16) -> isize;
        pub fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
        pub fn ReleaseMutex(handle: isize) -> i32;
        pub fn CloseHandle(handle: isize) -> i32;
    }
    pub const WAIT_OBJECT_0: u32 = 0;
    /// The thread that owned it ended without releasing it: ours now all the same.
    pub const WAIT_ABANDONED: u32 = 0x80;
}

/// Take the process lock named `name` (`Local\...`: one per user session), waiting up to `wait` for a Storylight that
/// is still exiting to let go of it.
pub fn acquire(name: &str, wait: Duration) -> Result<ProcessLock, Held> {
    #[cfg(windows)]
    {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe { sys::CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if handle == 0 {
            // No mutex to wait on: do not stop the app for a lock that cannot be made.
            return Ok(ProcessLock { handle: 0 });
        }
        let millis = wait.as_millis().min(u32::MAX as u128 - 1) as u32;
        match unsafe { sys::WaitForSingleObject(handle, millis) } {
            sys::WAIT_OBJECT_0 | sys::WAIT_ABANDONED => Ok(ProcessLock { handle }),
            _ => {
                unsafe { sys::CloseHandle(handle) };
                Err(Held)
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (name, wait);
        Ok(ProcessLock {})
    }
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.handle != 0 {
            unsafe {
                sys::ReleaseMutex(self.handle);
                sys::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// #412: while one holder has the lock another cannot take it (it waits the time it was given, then is told it is
    /// held), and once the holder lets go the next one gets it.
    #[test]
    fn a_second_holder_waits_for_the_first_and_gets_it_when_it_lets_go() {
        let name = format!("Local\\storylight-lock-test-{}", std::process::id());
        let (held_tx, held_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let n = name.clone();
        // the mutex belongs to the thread that takes it, so that thread keeps it and drops it
        let holder = std::thread::spawn(move || {
            let lock = acquire(&n, Duration::from_millis(500)).expect("the first takes it");
            held_tx.send(()).unwrap();
            let _ = release_rx.recv();
            drop(lock);
        });
        held_rx.recv().unwrap();
        let t = std::time::Instant::now();
        assert!(acquire(&name, Duration::from_millis(250)).is_err(), "held: the second does not get it");
        assert!(t.elapsed() >= Duration::from_millis(200), "and it waited for the time it was given");
        // a wait that outlasts the holder gets it
        let n2 = name.clone();
        let waiter = std::thread::spawn(move || acquire(&n2, Duration::from_secs(5)).is_ok());
        std::thread::sleep(Duration::from_millis(150));
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert!(waiter.join().unwrap(), "the waiting launch starts once the exiting one has let go");
    }
}

#[cfg(test)]
mod message_tests {
    /// The words a launch that did not start says; plain and without a way forward missing.
    #[test]
    fn the_still_closing_message_says_what_to_do() {
        assert_eq!(super::STILL_CLOSING, "Storylight is still closing; try again in a moment.");
    }
}
