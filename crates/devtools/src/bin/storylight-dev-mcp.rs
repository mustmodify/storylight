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
//!
//! `storylight-dev-mcp lease-wait --agent <name>` is not the server: it waits
//! for that agent's build lease to hold, checking the agent in every minute (so
//! the place in line is kept), prints each change of state, and exits 0 when the
//! lease holds, 1 when it ended or there is none. Run it in the background after
//! `build_lease_add`.
//!
//! `storylight-dev-mcp lease-run --agent <name> -- <command> [args...]` runs a
//! command while that agent holds a build lease, checking the agent in every
//! minute while it runs (a foreground build cannot call a dev tool), and exits
//! with the command's exit code. It refuses to run unless the lease is holding.

use std::io::{BufRead, Write};

use storylight_devtools::serve::{respond, server_version, SERVER_NAME};
use storylight_devtools::{lease_step, run_with_lease, DevSettings, LeaseStep};

fn main() {
    let mut repo = std::env::var("STORYLIGHT_REPO").unwrap_or_default();
    let mut waiting = false;
    let mut running = false;
    let mut wait_agent: Option<String> = None;
    let mut run_command: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "lease-wait" => waiting = true,
            "lease-run" => running = true,
            "--" if running => {
                run_command = args.by_ref().collect();
                break;
            }
            "--agent" => wait_agent = args.next(),
            "--repo" => repo = args.next().unwrap_or_default(),
            "--version" | "-V" => {
                println!("{SERVER_NAME} {}", server_version());
                return;
            }
            "--help" | "-h" => {
                println!(
                    "{SERVER_NAME} {}\nMCP server over stdio for the dev tools.\n  --repo <folder>   the Storylight git checkout (default: the current folder, or STORYLIGHT_REPO)\n  lease-wait --agent <name>   wait for that agent's build lease to hold, checking in every minute\n  lease-run --agent <name> -- <command>   run a command under the held lease, checking in every minute\n  --version",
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
    if waiting {
        let Some(agent) = wait_agent.filter(|a| !a.trim().is_empty()) else {
            eprintln!("lease-wait needs --agent <your session's name>");
            std::process::exit(2);
        };
        std::process::exit(wait_for_lease(&settings, agent.trim()));
    }
    if running {
        let Some(agent) = wait_agent.filter(|a| !a.trim().is_empty()) else {
            eprintln!("lease-run needs --agent <your session's name>");
            std::process::exit(2);
        };
        let Some((program, rest)) = run_command.split_first() else {
            eprintln!("lease-run needs a command after --, e.g. lease-run --agent <you> -- cargo test -j 2");
            std::process::exit(2);
        };
        match run_with_lease(&settings, agent.trim(), program, rest, std::time::Duration::from_secs(60)) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("lease-run: {e}");
                std::process::exit(3);
            }
        }
    }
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

/// Wait for `agent`'s build lease, one check-in a minute. Exit code: 0 holding,
/// 1 ended or none, 2 the store could not be read.
fn wait_for_lease(settings: &DevSettings, agent: &str) -> i32 {
    let mut last: Option<LeaseStep> = None;
    loop {
        let step = match lease_step(settings, agent) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("lease-wait: {e}");
                return 2;
            }
        };
        if last.as_ref() != Some(&step) {
            match &step {
                LeaseStep::None => println!("{agent} has no build lease"),
                LeaseStep::Waiting { position } => println!("waiting, position {position} in the queue"),
                LeaseStep::Holding { id } => println!("holding (lease {id}): run your command now"),
                LeaseStep::Ended { id, state } => println!("lease {id} is {state}"),
            }
            let _ = std::io::stdout().flush();
        }
        match step {
            LeaseStep::Holding { .. } => return 0,
            LeaseStep::None | LeaseStep::Ended { .. } => return 1,
            LeaseStep::Waiting { .. } => {}
        }
        last = Some(step);
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}
