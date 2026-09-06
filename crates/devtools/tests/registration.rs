//! How Claude Code finds the dev-tools server: `.mcp.json` (docs/design/dev-mcp.md).
//! The path it names must be where `scripts/install-dev-mcp.ps1` puts the exe, or
//! every session starts with no dev tools.

use std::path::Path;

fn repo_file(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[test]
fn mcp_json_registers_the_dev_server_at_the_path_the_install_script_writes() {
    let mcp: serde_json::Value = serde_json::from_str(&repo_file(".mcp.json")).expect(".mcp.json is JSON");
    let servers = &mcp["mcpServers"];
    assert!(servers["storylight"]["command"].is_string(), "the app's relay is still registered: {servers}");
    let dev = &servers["storylight-dev"];
    let command = dev["command"].as_str().unwrap_or_else(|| panic!("no storylight-dev server in .mcp.json: {servers}"));
    assert_eq!(command, "${LOCALAPPDATA}/Storylight/bin/storylight-dev-mcp.exe", "{dev}");
    // The installer's default destination is that folder.
    let script = repo_file("scripts/install-dev-mcp.ps1");
    assert!(script.contains("Join-Path $env:LOCALAPPDATA 'Storylight\\bin'"), "the install script's default folder moved");
    assert!(script.contains("storylight-dev-mcp.exe"));
}
