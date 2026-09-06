//! `storylight-dev-mcp`: the dev tools (todos, claims, status, build leases,
//! schema claims) as a standalone MCP server over stdio, so they work while the
//! Storylight app is closed (docs/design/dev-mcp.md).
//!
//! It opens `<repo>\.git\storylight-dev.sqlite` directly. The repo is the one the
//! process was started in (any worktree finds main's store, through git's common
//! dir), or `--repo <folder>`, or the `STORYLIGHT_REPO` environment variable. The
//! worktree root defaults to `<main checkout>-wt`; `STORYLIGHT_DEV_WORKTREE_ROOT`
//! overrides it. It answers the handshake even with no repo, so Claude Code
//! never marks it dead for the session; each tool call then says how to point it
//! at one. It exits when stdin closes.

use std::io::{BufRead, Write};

use storylight_devtools::serve::{respond, server_version, SERVER_NAME};
use storylight_devtools::DevSettings;

fn main() {
    let mut repo = std::env::var("STORYLIGHT_REPO").unwrap_or_default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--repo" => repo = args.next().unwrap_or_default(),
            "--version" | "-V" => {
                println!("{SERVER_NAME} {}", server_version());
                return;
            }
            "--help" | "-h" => {
                println!(
                    "{SERVER_NAME} {}\nMCP server over stdio for the dev_ tools.\n  --repo <folder>   the Storylight git checkout (default: the current folder, or STORYLIGHT_REPO)\n  --version",
                    server_version()
                );
                return;
            }
            other => {
                eprintln!("unknown argument {other}; see --help");
                std::process::exit(2);
            }
        }
    }
    if repo.is_empty() {
        repo = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    }
    let settings = DevSettings {
        dev_mode: true,
        repo,
        worktree_root: std::env::var("STORYLIGHT_DEV_WORKTREE_ROOT").unwrap_or_default(),
        max_builds: 1,
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        // Some Windows writers put a byte-order mark first; it is not JSON.
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(msg) => respond(&msg, &settings),
            Err(e) => Some(serde_json::json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("parse error: {e}") } })),
        };
        if let Some(r) = reply {
            if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() {
                break; // the client is gone
            }
        }
    }
}
