//! How Claude Code finds the dev-tools server: `.mcp.json` (docs/design/dev-mcp.md).
//! The path it names must be where `scripts/dev-mcp-install.ps1` puts the exe, or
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
    // The installer's real-folder destination is that folder (and it also writes each
    // Claude package's private copy of it, which is where sessions actually look).
    let script = repo_file("scripts/dev-mcp-install.ps1");
    assert!(script.contains("Join-Path $LocalAppData 'Storylight\\bin'"), "the install script's default folder moved");
    assert!(script.contains("Packages") && script.contains("Claude_*"), "the install script no longer writes the Claude package copies");
    assert!(script.contains("storylight-dev-mcp.exe"));
}
