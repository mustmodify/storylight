//! `storylight-mcp` — the thin MCP relay.
//!
//! Claude Code spawns this tiny binary as its MCP server. It does nothing but
//! pump JSON-RPC bytes between its own stdio and the running Storylight app's
//! MCP named pipe. The actual server — tools, catalog reads, the current screen —
//! lives in the app process, so there is never a second copy of the app, nothing
//! here opens the catalog, and this binary never locks `storylight.exe`.
//!
//! Lifetime is just the connection: it exits as soon as EITHER side closes — the
//! app going away breaks the pipe, the client disconnecting closes stdin. It is
//! stateless (a byte relay), so a hard stop is safe and needs no shutdown
//! protocol. If the app is not running there is no pipe to connect to — we say so
//! and exit, which the MCP client surfaces as "server unavailable".
//!
//! Windows for now; a Unix port swaps the pipe path for a socket at this one seam.

use std::fs::OpenOptions;
use std::io;
use std::sync::mpsc;
use std::thread;

/// Must match the app's `serve_pipe` (app/src-tauri/src/mcp.rs). NT object
/// namespace, so it is not affected by the MSIX %APPDATA% redirection.
const PIPE: &str = r"\\.\pipe\storylight-mcp";

fn main() {
    // Duplex connect to the running app. Failure means the app isn't running.
    let pipe = match OpenOptions::new().read(true).write(true).open(PIPE) {
        Ok(p) => p,
        Err(_) => {
            eprintln!(
                "Storylight is not running. Open the Storylight app and try again — its MCP \
                 server lives in the running app; this is only a thin relay to it."
            );
            std::process::exit(1);
        }
    };
    let mut pipe_w = match pipe.try_clone() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("storylight-mcp: could not clone the pipe handle: {e}");
            std::process::exit(1);
        }
    };
    let mut pipe_r = pipe;

    // Signal on whichever direction ends first, then exit (dropping the other
    // copy kills its blocked thread on process exit).
    let (done, ended) = mpsc::channel::<()>();

    let up = done.clone();
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin(), &mut pipe_w); // requests
        let _ = up.send(());
    });
    thread::spawn(move || {
        let _ = io::copy(&mut pipe_r, &mut io::stdout()); // replies + notifications
        let _ = done.send(());
    });

    let _ = ended.recv();
}
