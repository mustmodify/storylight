//! The channel between the running Storylight window and a short-lived
//! `storylight.exe --mcp` process asking what screen the user is on.
//!
//! A **named pipe**, not a file. `--mcp` is a separate process from the GUI —
//! same binary, different instance — so it needs real IPC. A file would work
//! but answers with whatever was last written, which is a lie the moment the
//! app closes or changes screen; the pipe either answers live or fails to
//! connect, and "failed to connect" is exactly "the app isn't running".
//!
//! It also sidesteps the MSIX landmine: a process spawned by the Claude
//! desktop app has its %APPDATA% redirected into a package container, so any
//! file rendezvous has to dodge AppData. Pipe names live in the NT object
//! namespace, which is not redirected
//! (docs/incident-2026-08-08-appdata-and-review.md).
//!
//! Windows-only, like the rest of the shell's platform layer. A Unix port
//! swaps this module for a socket at the same two-function seam
//! (`serve` on the app side, `query` on the client side).

use std::sync::{Arc, Mutex};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, OPEN_EXISTING,
    PIPE_ACCESS_OUTBOUND,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

/// Per-user would be tidier, but this is a single-user desktop app and the
/// name has to be agreed on by two processes with nothing else in common.
const PIPE_NAME: PCWSTR = w!(r"\\.\pipe\storylight-ui");

/// The screen the UI last reported, as the JSON the client receives verbatim.
/// `None` until the webview reports for the first time.
pub type Shared = Arc<Mutex<Option<String>>>;

/// Serve the current screen to anyone who connects, forever. One connection
/// per answer: the client connects, reads to EOF, and goes away.
///
/// Runs on its own thread — every call here blocks, and none of it may touch
/// the UI thread. A failure to create the pipe is not fatal to the app: the
/// feature simply goes dark, so we back off and retry rather than panicking.
pub fn serve(state: Shared) {
    crate::applog::sys("UI pipe server starting");
    loop {
        let pipe = unsafe {
            CreateNamedPipeW(
                PIPE_NAME,
                PIPE_ACCESS_OUTBOUND,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                None,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            // Nothing we can do about it; the feature goes dark rather than
            // taking the app down. Back off so this can't spin.
            crate::applog::warn(
                "sys",
                &format!("UI pipe unavailable: {}", std::io::Error::last_os_error()),
            );
            std::thread::sleep(std::time::Duration::from_secs(5));
            continue;
        }

        // Blocks until a client shows up. ERROR_PIPE_CONNECTED (a client that
        // raced in before this call) is success, not failure.
        let _ = unsafe { ConnectNamedPipe(pipe, None) };

        let body = state
            .lock()
            .ok()
            .and_then(|s| s.clone())
            .unwrap_or_else(|| "{}".to_string());
        let mut written = 0u32;
        let _ = unsafe { WriteFile(pipe, Some(body.as_bytes()), Some(&mut written), None) };

        let _ = unsafe { DisconnectNamedPipe(pipe) };
        let _ = unsafe { CloseHandle(pipe) };
    }
}

/// Ask the running app for its current screen. `None` means nothing is
/// listening — the app is not running.
pub fn query() -> Option<String> {
    // One retry: the server closes and re-creates its instance between
    // clients, so a query landing in that gap sees no pipe for a moment.
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        let handle = unsafe {
            CreateFileW(
                PIPE_NAME,
                GENERIC_READ.0,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        let Ok(handle) = handle else { continue };
        if handle == INVALID_HANDLE_VALUE {
            continue;
        }

        let mut out = Vec::new();
        let mut buf = [0u8; 512];
        loop {
            let mut read = 0u32;
            let ok = unsafe { ReadFile(handle, Some(&mut buf), Some(&mut read), None) };
            if ok.is_err() || read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
        let _ = unsafe { CloseHandle(handle) };
        if !out.is_empty() {
            return String::from_utf8(out).ok();
        }
    }
    None
}
