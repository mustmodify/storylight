//! `storylight-mcp` — the thin MCP relay.
//!
//! Claude Code spawns this tiny binary as its MCP server. The real server — tools,
//! catalog reads, the current screen — lives in the running Storylight app, behind
//! an MCP named pipe. This relay forwards every request the app owns (`tools/list`,
//! `tools/call`, …) to that pipe, so there is never a second copy of the app,
//! nothing here opens the catalog, and this binary never locks `storylight.exe`.
//!
//! It answers exactly two things itself, and only so it can survive the app not
//! being up yet:
//!   * the `initialize` handshake — a local, app-independent reply. Without this a
//!     relay spawned while the app is down would fail its handshake and Claude Code
//!     would mark the whole server dead for the session (it never respawns one). By
//!     answering here we stay connected and pick the pipe up the moment the app
//!     appears, mid-session.
//!   * `tools/list` *only while the app is down* — a static fallback copy of the
//!     app's schemas (the dev tools are not among them: they are the
//!     standalone server `storylight-dev-mcp`), so the tools are visible and
//!     callable the instant the app comes up. When the app is up we forward the real list; and on the first
//!     forward after a down spell we send `notifications/tools/list_changed`, which
//!     Claude Code honors mid-session, so the fallback is replaced by the app's own
//!     list. The schemas are not duplicated: this binary and the app both compile
//!     in the same `crates/mcp-proxy/tools.json` (the app's `tools()` parses it),
//!     so the fallback can only differ from the live list when the two binaries
//!     were built from different commits — and the notification corrects that.
//!
//! The relay never exits on a missing or broken pipe — only when its own stdin
//! closes (Claude Code gone). The app serves many relays at once (one per open
//! Claude session) and re-accepts after each disconnect. Its request handling is
//! stateless per message, so
//! reconnecting across an app restart needs no session state on either side.
//!
//! It also has a one-shot command-line mode, for a Claude session (or a person)
//! that wants to call a tool without being an MCP client — typically an authoring
//! session smoke-testing a tool it just added, which its own frozen tool list
//! cannot see (TODO #155):
//!
//! ```text
//! storylight-mcp list                        # tool names + first sentence
//! storylight-mcp list <tool>                 # full description + arguments
//! storylight-mcp call <tool> ['<json args>']
//! ```
//!
//! `call` prints each text block of the reply and saves each image block to a
//! temp file, printing its path. Exit codes: 0 ok, 1 the tool reported an
//! error, 2 bad usage, 3 the app is not running.
//!
//! Windows for now; a Unix port swaps the pipe path for a socket at this one seam.

use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};

use serde_json::{json, Value};

/// Must match the app's `serve_pipe` (app/src-tauri/src/mcp.rs). NT object
/// namespace, so it is not affected by the MSIX %APPDATA% redirection.
const PIPE: &str = r"\\.\pipe\storylight-mcp";

/// The one program the relay will talk to: the Storylight app. Matched by file name, so a build in any folder works.
const SERVER_EXE: &str = "storylight.exe";

/// Who answers the pipe (#394). Opening a pipe by name connects to whoever created it, so before a request goes anywhere
/// the relay asks Windows which process is on the other end: it must be `storylight.exe`, run by the user the relay runs
/// as. Anything else could read the session's tool calls and write its replies.
#[cfg(windows)]
mod server_check {
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// `Ok` when the process serving `file` (a pipe the relay opened) is a program named `expected_exe`, run by the user
    /// this process runs as.
    pub fn check(file: &File, expected_exe: &str) -> Result<(), String> {
        let pipe = HANDLE(file.as_raw_handle() as _);
        let mut pid = 0u32;
        unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) }.map_err(|e| format!("could not tell which program answers the pipe ({e})"))?;
        let server = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .map(Owned)
            .map_err(|e| format!("could not look at the program that answers the pipe (process {pid}: {e})"))?;
        let image = image_name(server.0)?;
        let name = std::path::Path::new(&image).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !name.eq_ignore_ascii_case(expected_exe) {
            return Err(format!("the program answering the pipe is {name}, not {expected_exe}"));
        }
        if user_of(server.0)? != user_of(unsafe { GetCurrentProcess() })? {
            return Err(format!("{name} (process {pid}) answers the pipe but runs as another user"));
        }
        Ok(())
    }

    /// Closes the handle when it goes out of scope.
    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// The full path of the program a process runs.
    fn image_name(process: HANDLE) -> Result<String, String> {
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }
            .map_err(|e| format!("could not read the name of the program that answers the pipe ({e})"))?;
        Ok(String::from_utf16_lossy(&buf[..len as usize]))
    }

    /// The SID (as bytes) of the user a process runs as.
    fn user_of(process: HANDLE) -> Result<Vec<u8>, String> {
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.map_err(|e| format!("could not read who runs the program that answers the pipe ({e})"))?;
        let token = Owned(token);
        let mut buf = vec![0u8; 512];
        let mut needed = 0u32;
        unsafe { GetTokenInformation(token.0, TokenUser, Some(buf.as_mut_ptr() as _), buf.len() as u32, &mut needed) }
            .map_err(|e| format!("could not read who runs the program that answers the pipe ({e})"))?;
        let sid = unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid };
        let len = unsafe { GetLengthSid(sid) } as usize;
        Ok(unsafe { std::slice::from_raw_parts(sid.0 as *const u8, len) }.to_vec())
    }
}

const APP_DOWN: &str = "Storylight is not running. Open the Storylight app and try \
    again — the tools live in the running app; this relay stays connected and reaches \
    them the moment it is up.";

/// Reads the app's pipe without sitting in a blocking read (#394, found while testing it). On Windows a read that is waiting
/// on a pipe handle holds up every write on the same handle, a duplicate included, so a `notifications/cancelled` written
/// while the relay waits for a reply would stay stuck until the reply came and the cancel would be useless. This asks first
/// how many bytes are waiting (`PeekNamedPipe`, which returns at once) and reads only those, napping 1 ms and then up to
/// 20 ms between looks. A pipe the app has closed reads as the end of input.
#[cfg(windows)]
mod pipe_read {
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::windows::io::AsRawHandle;
    use std::time::Duration;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::PeekNamedPipe;

    pub struct PipeReader(pub File);

    impl Read for PipeReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut nap = Duration::from_millis(1);
            loop {
                let mut waiting = 0u32;
                if unsafe { PeekNamedPipe(HANDLE(self.0.as_raw_handle() as _), None, 0, None, Some(&mut waiting), None) }.is_err() {
                    return Ok(0);
                }
                if waiting > 0 {
                    return (&self.0).read(buf);
                }
                std::thread::sleep(nap);
                nap = (nap * 2).min(Duration::from_millis(20));
            }
        }
    }
}

/// What a caller is told when a WRITE was sent to the app and the connection closed before any reply: the app may have applied it.
/// The relay never sends it again (MCP-36).
const WRITE_UNKNOWN: &str = "The connection to Storylight closed during this call, so the change may or may not have been applied. \
    Check with a read (history_list, frame_list, ...) before trying again; the relay does not resend a write.";

/// What to tell the caller when no request got through: the app is not running, or something else holds its pipe.
fn down_text(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::PermissionDenied {
        e.to_string()
    } else if e.kind() == io::ErrorKind::ConnectionAborted && e.to_string() == WRITE_UNKNOWN {
        WRITE_UNKNOWN.to_string()
    } else {
        APP_DOWN.to_string()
    }
}

/// Fallback answer to `tools/list` while the app is down. The app's `tools()`
/// parses this same file, so there is one definition of every tool, not two. Used
/// only when the pipe cannot be reached — a live app always serves its own list,
/// and a `tools/list_changed` notification refreshes the client off this the first
/// time the app answers.
const TOOLS_FALLBACK: &str = include_str!("../tools.json");

/// The fallback list: every tool in `tools.json`. The dev tools are not in
/// it; they are the standalone server `storylight-dev-mcp` (crates/devtools),
/// which answers without the app.
fn fallback_tools() -> Value {
    serde_json::from_str(TOOLS_FALLBACK).expect("tools.json is valid JSON")
}

/// A duplex connection to the app's pipe: a buffered reader for line-framed replies
/// and a second handle to write requests.
struct Pipe {
    reader: Box<dyn BufRead + Send>,
    /// Shared so a `notifications/cancelled` can be written to the connection a call is running on.
    writer: std::sync::Arc<std::sync::Mutex<Box<dyn Write + Send>>>,
}

/// How a request gets its connection to the app. The relay's is [`Pipe::connect`]; a test hands in its own.
type Connect = dyn Fn() -> io::Result<Pipe> + Send + Sync;

/// What the relay writes to Claude Code. A reply is one line, written in one call under one lock, so replies
/// from requests running side by side never interleave.
#[derive(Clone)]
struct Out(std::sync::Arc<std::sync::Mutex<Box<dyn Write + Send>>>);

impl Out {
    fn new(w: impl Write + Send + 'static) -> Out {
        Out(std::sync::Arc::new(std::sync::Mutex::new(Box::new(w))))
    }
}

impl Write for Out {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).write(buf)
    }
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).write_all(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).flush()
    }
}

impl Pipe {
    fn new(reader: Box<dyn BufRead + Send>, writer: Box<dyn Write + Send>) -> Pipe {
        Pipe { reader, writer: std::sync::Arc::new(std::sync::Mutex::new(writer)) }
    }

    /// Open the app's pipe. The app keeps one instance listening and makes the
    /// next only once a client has taken it, so a relay racing another session's
    /// relay can briefly find every instance busy (ERROR_PIPE_BUSY) or, in the
    /// gap before the next is created, none at all (not found). Retry both for a
    /// moment; a pipe that stays missing means the app is down.
    fn connect() -> io::Result<Pipe> {
        const PIPE_BUSY: i32 = 231;
        const NOT_FOUND: i32 = 2;
        let mut busy_tries = 20; // x 50 ms
        let mut missing_tries = 3; // x 20 ms
        let file = loop {
            match OpenOptions::new().read(true).write(true).open(PIPE) {
                Ok(f) => break f,
                Err(e) if e.raw_os_error() == Some(PIPE_BUSY) && busy_tries > 0 => {
                    busy_tries -= 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) if e.raw_os_error() == Some(NOT_FOUND) && missing_tries > 0 => {
                    missing_tries -= 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => return Err(e),
            }
        };
        // Whoever created the name answered; make sure it is the app, run by this user, before anything is sent.
        #[cfg(windows)]
        server_check::check(&file, SERVER_EXE).map_err(|why| io::Error::new(io::ErrorKind::PermissionDenied, format!("Storylight's MCP pipe is served by the wrong program, so nothing was sent: {why}.")))?;
        let writer = file.try_clone()?;
        #[cfg(windows)]
        let reader: Box<dyn BufRead + Send> = Box::new(BufReader::new(pipe_read::PipeReader(file)));
        #[cfg(not(windows))]
        let reader: Box<dyn BufRead + Send> = Box::new(BufReader::new(file));
        Ok(Pipe::new(reader, Box::new(writer)))
    }

    /// Send one request line and read its single reply line (returned with its
    /// trailing newline). The app answers every request with exactly one line and
    /// never pushes unsolicited messages, so this stays in lock-step.
    ///
    /// The error says whether the line was written: a request that was never written cannot have been applied, so it is safe to send
    /// again; one that was written and got no reply may have been.
    fn request(&mut self, line: &str) -> Result<String, (io::Error, bool)> {
        {
            let mut w = self.writer.lock().unwrap_or_else(|p| p.into_inner());
            w.write_all(format!("{line}\n").as_bytes()).map_err(|e| (e, false))?;
            w.flush().map_err(|e| (e, false))?;
        }
        let mut reply = String::new();
        match self.reader.read_line(&mut reply) {
            Ok(0) => Err((io::Error::new(io::ErrorKind::UnexpectedEof, "pipe closed"), true)),
            Ok(_) => Ok(reply),
            Err(e) => Err((e, true)),
        }
    }
}

/// Whether `line` is a request that changes something: a `tools/call` of a tool that is not a read. Tools are named noun first,
/// verb last, and the reads end in `_get`, `_list`, `_search` or `_render`; any other tool, and anything unreadable, counts as a write.
/// Every other method (initialize, tools/list, ping) reads.
fn is_write(line: &str) -> bool {
    let Ok(msg) = serde_json::from_str::<Value>(line) else { return true };
    if msg.get("method").and_then(Value::as_str) != Some("tools/call") {
        return false;
    }
    let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
    !(name.contains('_') && matches!(name.rsplit('_').next(), Some("get" | "list" | "search" | "render")))
}

/// Forward `line` to the app, (re)connecting as needed. One reconnect retry covers an app that restarted since the last request; a
/// failure here means it is down. A request that was written and got no reply is sent again only if it reads: a write may have been
/// applied before the connection dropped, and sending it twice would change things twice (MCP-36), so it ends in [`WRITE_UNKNOWN`].
fn forward(slot: &mut Option<Pipe>, line: &str, connect: &Connect) -> io::Result<String> {
    let mut last = None;
    for _ in 0..2 {
        if slot.is_none() {
            *slot = Some(connect()?);
        }
        match slot.as_mut().unwrap().request(line) {
            Ok(reply) => return Ok(reply),
            Err((e, sent)) => {
                *slot = None; // drop the broken handle and try one fresh connect
                if sent && is_write(line) {
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, WRITE_UNKNOWN));
                }
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::Other, "pipe unavailable")))
}

fn send(out: &mut impl Write, msg: &Value) {
    let mut line = msg.to_string();
    line.push('\n');
    let _ = out.write_all(line.as_bytes());
    let _ = out.flush();
}

fn reply(out: &mut impl Write, id: &Value, result: Value) {
    send(out, &json!({ "jsonrpc": "2.0", "id": id, "result": result }));
}

fn error(out: &mut impl Write, id: &Value, code: i32, message: &str) {
    send(out, &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(cli(&args));
    }
    relay();
}

/// The one-shot command-line mode (see the module docs). Returns the exit code.
fn cli(args: &[String]) -> i32 {
    const USAGE: &str = "usage:\n  storylight-mcp list [<tool>]\n  storylight-mcp call <tool> ['<json args>']\n\n\
        With no arguments it runs as the MCP relay Claude Code spawns.";
    match args[0].as_str() {
        "list" => {
            let tools: Value = serde_json::from_str(TOOLS_FALLBACK).expect("tools.json is valid JSON");
            let all = tools.as_array().cloned().unwrap_or_default();
            // `list <tool>`: everything a caller needs to form the arguments.
            if let Some(want) = args.get(1) {
                let Some(t) = all.iter().find(|t| t["name"].as_str() == Some(want.as_str())) else {
                    eprintln!("no tool named {want}; `storylight-mcp list` shows them all");
                    return 2;
                };
                println!("{want}\n\n{}\n", t["description"].as_str().unwrap_or(""));
                let schema = &t["inputSchema"];
                let required: Vec<&str> = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                    .collect();
                println!("arguments:");
                for (k, p) in schema["properties"].as_object().into_iter().flatten() {
                    let ty = match &p["type"] {
                        Value::String(s) => s.clone(),
                        Value::Array(a) => a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join("|"),
                        _ => "object".into(),
                    };
                    let req = if required.contains(&k.as_str()) { "required" } else { "optional" };
                    println!("  {k} ({ty}, {req}) - {}", p["description"].as_str().unwrap_or(""));
                }
                return 0;
            }
            for t in &all {
                let name = t["name"].as_str().unwrap_or("?");
                println!("{name:22} {}", first_sentence(t["description"].as_str().unwrap_or("")));
            }
            println!("\n`storylight-mcp list <tool>` shows one tool's full description and arguments.");
            println!("(from this binary's tools.json; an app built from another commit may differ)");
            0
        }
        "call" if args.len() >= 2 => {
            let arguments: Value = match args.get(2) {
                None => json!({}),
                Some(raw) => match serde_json::from_str(raw) {
                    Ok(v @ Value::Object(_)) => v,
                    Ok(_) => {
                        eprintln!("arguments must be a JSON object, e.g. {{\"collection_id\":\"...\"}}");
                        return 2;
                    }
                    Err(e) => {
                        eprintln!("arguments are not valid JSON ({e})");
                        return 2;
                    }
                },
            };
            let req = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": args[1], "arguments": arguments }
            });
            let mut pipe = None;
            let raw = match forward(&mut pipe, &req.to_string(), &Pipe::connect) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("{}", down_text(&e));
                    return 3; // distinct from a tool error, so a script can tell them apart
                }
            };
            let reply: Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("the app sent an unreadable reply ({e}): {raw}");
                    return 1;
                }
            };
            if let Some(err) = reply.get("error") {
                eprintln!("error: {}", err["message"].as_str().unwrap_or("(no message)"));
                return 1;
            }
            let result = &reply["result"];
            print_content(result);
            if result["isError"].as_bool() == Some(true) {
                1
            } else {
                0
            }
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

/// The first sentence of a description, for `list`. A naive split on ". " cuts
/// "e.g. 'soft'" in half, so abbreviations don't end a sentence.
fn first_sentence(desc: &str) -> &str {
    let mut from = 0;
    while let Some(i) = desc[from..].find(". ") {
        let end = from + i;
        let before = &desc[..end];
        if before.ends_with("e.g") || before.ends_with("i.e") || before.ends_with("etc") {
            from = end + 2;
            continue;
        }
        return &desc[..end];
    }
    desc
}

/// Print a tool result's content blocks: text as-is, and each image written to a
/// temp file whose path is printed, so the caller can open it (Claude Code's Read
/// tool displays images).
fn print_content(result: &Value) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    for (i, block) in result["content"].as_array().into_iter().flatten().enumerate() {
        match block["type"].as_str() {
            Some("text") => println!("{}", block["text"].as_str().unwrap_or("")),
            Some("image") => {
                let ext = if block["mimeType"].as_str() == Some("image/png") { "png" } else { "jpg" };
                let path = std::env::temp_dir().join(format!("storylight-mcp-{stamp}-{i}.{ext}"));
                let saved = decode_base64(block["data"].as_str().unwrap_or(""))
                    .ok_or_else(|| "not valid base64".to_string())
                    .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
                match saved {
                    Ok(()) => println!("[image: {}]", path.display()),
                    Err(e) => println!("[image could not be saved: {e}]"),
                }
            }
            other => println!("[{} block]", other.unwrap_or("unknown")),
        }
    }
}

/// Standard padded base64, decoded by hand so the relay keeps its single
/// dependency. `None` on any character outside the alphabet.
fn decode_base64(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if c == b'=' { 0 } else { val(c)? };
            n |= v << (18 - 6 * i as u32);
        }
        // A full chunk carries 3 bytes; each '=' (or a short final chunk) drops one.
        let keep = (chunk.len() * 6 / 8).saturating_sub(pad);
        out.extend_from_slice(&n.to_be_bytes()[1..1 + keep]);
    }
    Some(out)
}

/// The MCP relay proper: pump JSON-RPC between Claude Code's stdio and the app.
fn relay() {
    let connect: std::sync::Arc<Connect> = std::sync::Arc::new(Pipe::connect);
    relay_with(io::stdin().lock(), Out::new(io::stdout()), connect);
}

/// [`relay`] over any input, output and way of reaching the app.
///
/// Each request the app owns is forwarded on its own thread and connection (a connection the app serves in
/// turn is one request at a time, as it always has), so a slow call, a 13 s contact sheet, does not hold up
/// the fast ones behind it: Claude Code sends the next request without waiting, and its reply goes out as
/// soon as it is ready, in whatever order (JSON-RPC pairs by id, #400). Against an app that serves one
/// request at a time per connection this changes nothing it can see; against an older relay the app is
/// unchanged (this slice touches only the relay).
fn relay_with(input: impl BufRead, mut out: Out, connect: std::sync::Arc<Connect>) {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::sync::{Arc, Mutex};

    // Connections that finished a request and can take the next, so a run of calls reuses them.
    let idle: Arc<Mutex<Vec<Pipe>>> = Arc::new(Mutex::new(Vec::new()));
    // Whether we have answered tools/list from the fallback because the app was
    // down, and so still owe the client a refresh once the app answers for real.
    let owes_refresh = Arc::new(AtomicBool::new(false));
    let mut running: Vec<std::thread::JoinHandle<()>> = Vec::new();
    // The connection each request in flight is on, by request id, so a cancel finds it (#400).
    type Writer = Arc<Mutex<Box<dyn Write + Send>>>;
    let in_flight: Arc<Mutex<std::collections::HashMap<String, Writer>>> = Arc::new(Mutex::new(Default::default()));

    for line in input.lines() {
        let Ok(line) = line else { break }; // stdin closed: Claude Code is gone
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                send(&mut out, &json!({
                    "jsonrpc": "2.0", "id": Value::Null,
                    "error": { "code": -32700, "message": "Parse error" }
                }));
                continue;
            }
        };

        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();

        // Notifications (no id) never get a reply. The one the app acts on is `cancelled`: it goes to the
        // connection the request is running on, as one line, and the app stops the call at its next stop
        // point. An app that does not know it reads it after the call and ignores it. The rest are dropped.
        if id.is_null() {
            if msg.get("method").and_then(|m| m.as_str()) == Some("notifications/cancelled") {
                if let Some(req) = msg.pointer("/params/requestId") {
                    let target = in_flight.lock().unwrap_or_else(|p| p.into_inner()).get(&req.to_string()).cloned();
                    if let Some(w) = target {
                        let mut w = w.lock().unwrap_or_else(|p| p.into_inner());
                        let _ = w.write_all(format!("{line}\n").as_bytes()).and_then(|_| w.flush());
                    }
                }
            }
            continue;
        }

        match method.as_str() {
            // Answered locally so the relay's handshake never depends on the app.
            // We advertise listChanged because we send that notification ourselves.
            "initialize" => {
                let ver = msg
                    .get("params")
                    .and_then(|p| p.get("protocolVersion"))
                    .cloned()
                    .unwrap_or_else(|| json!("2025-06-18"));
                reply(&mut out, &id, json!({
                    "protocolVersion": ver,
                    "capabilities": { "tools": { "listChanged": true } },
                    "serverInfo": { "name": "storylight", "version": env!("CARGO_PKG_VERSION") }
                }));
            }
            "ping" => reply(&mut out, &id, json!({})),

            // Everything the app owns is forwarded, each request on a thread of its own. While the app is
            // down we keep the session alive with a fallback list / a readable tool error.
            _ => {
                let (mut out, idle, owes_refresh, connect) = (out.clone(), idle.clone(), owes_refresh.clone(), connect.clone());
                let in_flight = in_flight.clone();
                running.retain(|h| !h.is_finished());
                running.push(std::thread::spawn(move || {
                    let mut slot = idle.lock().unwrap_or_else(|p| p.into_inner()).pop();
                    if slot.is_none() {
                        slot = connect().ok();
                    }
                    let key = id.to_string();
                    if let Some(pipe) = &slot {
                        in_flight.lock().unwrap_or_else(|p| p.into_inner()).insert(key.clone(), pipe.writer.clone());
                    }
                    let result = forward(&mut slot, &line, &*connect);
                    in_flight.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
                    if let Some(pipe) = slot.take() {
                        idle.lock().unwrap_or_else(|p| p.into_inner()).push(pipe);
                    }
                    match result {
                        Ok(app_reply) => {
                            let _ = out.write_all(app_reply.as_bytes()); // already newline-terminated
                            let _ = out.flush();
                            if owes_refresh.swap(false, SeqCst) {
                                // The app is back: replace our fallback schemas with its own.
                                send(&mut out, &json!({
                                    "jsonrpc": "2.0", "method": "notifications/tools/list_changed"
                                }));
                            }
                        }
                        Err(e) => match method.as_str() {
                            "tools/list" => {
                                owes_refresh.store(true, SeqCst);
                                reply(&mut out, &id, json!({ "tools": fallback_tools() }));
                            }
                            // A tool call while down is tool output, not a protocol error,
                            // so the model reads the reason and can retry once the app is up.
                            "tools/call" => reply(&mut out, &id, json!({
                                "content": [{ "type": "text", "text": down_text(&e) }],
                                "isError": true
                            })),
                            _ => error(&mut out, &id, -32603, &down_text(&e)),
                        },
                    }
                }));
            }
        }
    }
    // Claude Code closed its end: let the requests already running answer.
    for h in running {
        let _ = h.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the app: one request per connection, in order, as the app serves a connection. A reply
    /// to `tools/call` with name "slow" waits for `gate`; everything else answers at once.
    fn fake_app(gate: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>, wrote: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> std::sync::Arc<Connect> {
        use std::sync::mpsc::{channel, Receiver};
        struct Lines(Receiver<Vec<u8>>, Vec<u8>);
        impl io::Read for Lines {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.1.is_empty() {
                    match self.0.recv() {
                        Ok(b) => self.1 = b,
                        Err(_) => return Ok(0),
                    }
                }
                let n = buf.len().min(self.1.len());
                buf[..n].copy_from_slice(&self.1[..n]);
                self.1.drain(..n);
                Ok(n)
            }
        }
        struct Tx(std::sync::mpsc::Sender<Vec<u8>>, std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl Write for Tx {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.1.lock().unwrap().push(String::from_utf8_lossy(b).trim().to_string());
                let _ = self.0.send(b.to_vec());
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        std::sync::Arc::new(move || {
            let (to_app, app_in) = channel::<Vec<u8>>();
            let (from_app, relay_in) = channel::<Vec<u8>>();
            let (gate, wrote) = (gate.clone(), wrote.clone());
            std::thread::spawn(move || {
                let mut lines = BufReader::new(Lines(app_in, Vec::new()));
                loop {
                    let mut l = String::new();
                    if lines.read_line(&mut l).unwrap_or(0) == 0 {
                        return;
                    }
                    let msg: Value = serde_json::from_str(&l).unwrap();
                    if msg["params"]["name"] == "slow" {
                        let (m, cv) = &*gate;
                        let mut open = m.lock().unwrap();
                        while !*open {
                            open = cv.wait(open).unwrap();
                        }
                    }
                    let _ = from_app.send(format!("{}\n", json!({"jsonrpc":"2.0","id":msg["id"],"result":{"echo":msg["params"]["name"]}})).into_bytes());
                }
            });
            Ok(Pipe::new(Box::new(BufReader::new(Lines(relay_in, Vec::new()))), Box::new(Tx(to_app, wrote.clone()))))
        })
    }

    #[derive(Clone, Default)]
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// #400: a slow call does not hold up the calls behind it. The slow one is sent first, and the fast one's
    /// reply is written while it is still waiting; the slow one's reply follows once it can, paired by id.
    /// The stand-in app answers one request per connection in order, as the app has always done, so this is
    /// the new relay against an unchanged app.
    #[test]
    fn a_slow_call_does_not_hold_up_a_fast_one() {
        let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let sink = Sink::default();
        let (g2, s2) = (gate.clone(), sink.clone());
        let call = |id: i64, name: &str| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":{}}}).to_string();
        // Claude Code's stdin: the slow call, the fast call, then it waits (the reader blocks) until released.
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        struct Stdin(std::sync::mpsc::Receiver<Vec<u8>>, Vec<u8>);
        impl io::Read for Stdin {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.1.is_empty() {
                    match self.0.recv() {
                        Ok(b) => self.1 = b,
                        Err(_) => return Ok(0),
                    }
                }
                let n = buf.len().min(self.1.len());
                buf[..n].copy_from_slice(&self.1[..n]);
                self.1.drain(..n);
                Ok(n)
            }
        }
        let relay = std::thread::spawn(move || relay_with(BufReader::new(Stdin(rx, Vec::new())), Out::new(s2), fake_app(g2, Default::default())));
        tx.send(format!("{}\n{}\n", call(1, "slow"), call(2, "fast")).into_bytes()).unwrap();
        let seen = |id: i64| String::from_utf8(sink.0.lock().unwrap().clone()).unwrap().lines().any(|l| serde_json::from_str::<Value>(l).is_ok_and(|v| v["id"] == id));
        let t = std::time::Instant::now();
        while !seen(2) {
            assert!(t.elapsed() < std::time::Duration::from_secs(5), "the fast call waited behind the slow one");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!seen(1), "the slow call has not answered yet");
        {
            let (m, cv) = &*gate;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        drop(tx); // stdin closes: the relay lets the running call answer, then ends
        relay.join().unwrap();
        assert!(seen(1), "the slow call's reply arrives once it can");
        let text = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        for l in text.lines() {
            assert!(serde_json::from_str::<Value>(l).is_ok(), "every reply is one intact line: {l}");
        }
    }

    /// #400: a `notifications/cancelled` is written, as one line, to the connection the named request is
    /// running on, and only to that one; one for a request that is not running goes nowhere. The stand-in
    /// app reads one request per connection in order, as an older app does, and ignores what it cannot read
    /// yet: the old app against this relay.
    #[test]
    fn a_cancel_reaches_the_connection_its_request_is_on() {
        let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let wrote: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let sink = Sink::default();
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        struct Stdin(std::sync::mpsc::Receiver<Vec<u8>>, Vec<u8>);
        impl io::Read for Stdin {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.1.is_empty() {
                    match self.0.recv() {
                        Ok(b) => self.1 = b,
                        Err(_) => return Ok(0),
                    }
                }
                let n = buf.len().min(self.1.len());
                buf[..n].copy_from_slice(&self.1[..n]);
                self.1.drain(..n);
                Ok(n)
            }
        }
        let (g2, s2, w2) = (gate.clone(), sink.clone(), wrote.clone());
        let relay = std::thread::spawn(move || relay_with(BufReader::new(Stdin(rx, Vec::new())), Out::new(s2), fake_app(g2, w2)));
        let slow = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"slow","arguments":{}}});
        tx.send(format!("{slow}
").into_bytes()).unwrap();
        let t = std::time::Instant::now();
        while wrote.lock().unwrap().is_empty() {
            assert!(t.elapsed() < std::time::Duration::from_secs(5), "the request never reached the app");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let cancel = |id: i64| json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}).to_string();
        tx.send(format!("{}
{}
", cancel(99), cancel(1)).into_bytes()).unwrap();
        let t = std::time::Instant::now();
        while wrote.lock().unwrap().len() < 2 {
            assert!(t.elapsed() < std::time::Duration::from_secs(5), "the cancel never reached the app");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        let lines = wrote.lock().unwrap().clone();
        assert_eq!(lines.len(), 2, "only the cancel for the running request was sent: {lines:?}");
        let sent: Value = serde_json::from_str(&lines[1]).unwrap();
        assert_eq!((sent["method"].as_str(), sent["params"]["requestId"].clone()), (Some("notifications/cancelled"), json!(1)));
        {
            let (m, cv) = &*gate;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        drop(tx);
        relay.join().unwrap();
    }

    /// #394: the relay talks only to `storylight.exe` run by its own user. A pipe served by this test program is the right
    /// user and the wrong program, until the program is named for what it is.
    #[cfg(windows)]
    #[test]
    fn mcp_pipe_server_must_be_the_named_program_run_by_the_same_user() {
        use std::os::windows::io::FromRawHandle;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
        let name = format!(r"\\.\pipe\storylight-relay-check-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let server = unsafe { CreateNamedPipeW(PCWSTR(wide.as_ptr()), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 4, 4096, 4096, 0, None) };
        let _server = unsafe { std::fs::File::from_raw_handle(server.0 as _) };
        let client = OpenOptions::new().read(true).write(true).open(&name).unwrap();
        let me = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(server_check::check(&client, &me), Ok(()), "this program, this user");
        assert_eq!(server_check::check(&client, &me.to_uppercase()), Ok(()), "file names do not differ by case");
        let e = server_check::check(&client, SERVER_EXE).unwrap_err();
        assert!(e.contains(&me) && e.contains(SERVER_EXE), "it says who answered and who was expected: {e}");
    }

    /// #394: a line written to the app while the relay waits for a reply goes out at once (a `notifications/cancelled`
    /// for the request being waited on), instead of waiting behind the read.
    #[cfg(windows)]
    #[test]
    fn mcp_pipe_a_write_is_not_held_up_by_the_read_that_waits_for_the_reply() {
        use std::os::windows::io::FromRawHandle;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
        let name = format!(r"\\.\pipe\storylight-relay-duplex-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let server = unsafe { CreateNamedPipeW(PCWSTR(wide.as_ptr()), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 4, 4096, 4096, 0, None) };
        let server = unsafe { std::fs::File::from_raw_handle(server.0 as _) };
        let app = std::thread::spawn(move || {
            let _ = unsafe { ConnectNamedPipe(windows::Win32::Foundation::HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&server) as _), None) };
            let mut lines = BufReader::new(&server);
            let mut request = String::new();
            lines.read_line(&mut request).unwrap();
            let mut cancel = String::new();
            lines.read_line(&mut cancel).unwrap(); // the cancel arrives while the "tool" is still running
            (&server).write_all(b"{\"id\":1}\n").unwrap();
            (request, cancel)
        });
        let file = OpenOptions::new().read(true).write(true).open(&name).unwrap();
        let writer = std::sync::Arc::new(std::sync::Mutex::new(file.try_clone().unwrap()));
        let mut pipe = Pipe::new(Box::new(BufReader::new(pipe_read::PipeReader(file))), Box::new(writer.lock().unwrap().try_clone().unwrap()));
        let cancel_writer = writer.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            cancel_writer.lock().unwrap().write_all(b"cancel\n").unwrap();
        });
        let (done, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(pipe.request("request").map_err(|(e, _)| e));
        });
        let reply = answer.recv_timeout(std::time::Duration::from_secs(5)).expect("the cancel was held up by the read that waits for the reply").unwrap();
        assert_eq!(reply, "{\"id\":1}\n");
        canceller.join().unwrap();
        assert_eq!(app.join().unwrap(), ("request\n".to_string(), "cancel\n".to_string()));
    }

    #[test]
    fn base64_decodes_every_padding_case() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
        assert_eq!(decode_base64("Zg").unwrap(), b"f"); // unpadded tail
        assert!(decode_base64("Zm9v!").is_none());
    }

    #[test]
    fn tools_json_is_a_list_of_named_tools() {
        let tools: Value = serde_json::from_str(TOOLS_FALLBACK).unwrap();
        for t in tools.as_array().unwrap() {
            assert!(t["name"].is_string() && t["description"].is_string() && t["inputSchema"].is_object());
        }
    }

    /// JW's naming rule: lowercase letters, digits and underscores, at most 40
    /// characters. Clients qualify a name as mcp__<server>__<tool> and some
    /// (Codex) cap the whole at 64.
    #[test]
    fn every_tool_name_is_lowercase_snake_and_short() {
        let tools: Value = serde_json::from_str(TOOLS_FALLBACK).unwrap();
        let mut seen = std::collections::HashSet::new();
        for t in tools.as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            assert!(
                !name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
                "{name:?} must match ^[a-z0-9_]+$"
            );
            assert!(name.len() <= 40, "{name:?} is {} characters; the limit is 40", name.len());
            assert!(seen.insert(name), "{name:?} is listed twice");
        }
    }

    /// The dev tools moved to `storylight-dev-mcp`; neither the relay's list
    /// nor the app's (they share this file) may offer them a second time.
    #[test]
    fn the_relay_lists_no_dev_tools() {
        let shown = fallback_tools();
        let shown = shown.as_array().unwrap();
        // The dev tools' names (crates/devtools/tools.json): noun first, verb last.
        let dev_tools = [
            "todo_list", "todo_add", "todo_set", "claim_add", "claim_set", "claim_list", "status_add", "status_list",
            "build_lease_add", "build_lease_set", "build_lease_list", "schema_claim_add", "schema_claim_set", "schema_claim_list",
            "question_add", "question_list", "question_set",
        ];
        let dev: Vec<&str> = shown.iter().map(|t| t["name"].as_str().unwrap()).filter(|n| dev_tools.contains(n)).collect();
        assert!(dev.is_empty(), "the dev tools belong to storylight-dev-mcp, not tools.json: {dev:?}");
        assert!(shown.iter().any(|t| t["name"] == "collection_list"));
    }

    /// A pipe whose app applies each line it is sent (`applied`) and then answers per `answer`: `Some(reply)` or `None` for a connection
    /// that drops without replying.
    fn pipe_that(applied: std::sync::Arc<std::sync::Mutex<Vec<String>>>, answer: Option<&'static str>) -> Pipe {
        struct Rec(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl Write for Rec {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().push(String::from_utf8_lossy(b).trim().to_string());
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let reply: Vec<u8> = answer.map(|a| format!("{a}\n").into_bytes()).unwrap_or_default();
        Pipe::new(Box::new(BufReader::new(io::Cursor::new(reply))), Box::new(Rec(applied)))
    }

    /// MCP-36: the app applied a write and the connection dropped before the reply. The relay must not send it again: the app has ONE
    /// copy of it, and the caller is told it may or may not have happened. A read in the same position is retried and answered.
    #[test]
    fn a_write_whose_reply_was_lost_is_never_sent_again_but_a_read_is_retried() {
        use std::sync::{Arc, Mutex};
        let call = |name: &str| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}}).to_string();
        let applied: Arc<Mutex<Vec<String>>> = Default::default();
        let conns = Arc::new(Mutex::new(0usize));
        // the first connection takes the line and drops; the second answers
        let connect = {
            let (applied, conns) = (applied.clone(), conns.clone());
            move || {
                let mut n = conns.lock().unwrap();
                *n += 1;
                Ok(pipe_that(applied.clone(), if *n == 1 { None } else { Some(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#) }))
            }
        };
        let mut slot = None;
        let e = forward(&mut slot, &call("stack_set"), &connect).unwrap_err();
        assert_eq!(down_text(&e), WRITE_UNKNOWN, "the caller is told the write may have happened");
        assert_eq!(applied.lock().unwrap().len(), 1, "the app saw the write ONCE");
        assert_eq!(*conns.lock().unwrap(), 1, "and no second connection was made for it");
        assert!(slot.is_none());

        // a read that loses its reply is asked again, on a fresh connection
        applied.lock().unwrap().clear();
        *conns.lock().unwrap() = 0;
        let mut slot = None;
        let got = forward(&mut slot, &call("frame_list"), &connect).unwrap();
        assert!(got.contains(r#""ok":true"#), "{got}");
        assert_eq!(applied.lock().unwrap().len(), 2, "the read was sent twice: it changes nothing");

        // a write that never reached the app (no connection) is not a lost write: the plain "not running"
        let down = || Err(io::Error::new(io::ErrorKind::NotFound, "no pipe"));
        let mut slot = None;
        let e = forward(&mut slot, &call("stack_set"), &down).unwrap_err();
        assert_eq!(down_text(&e), APP_DOWN);
    }

    #[test]
    fn only_a_tools_call_of_a_non_read_tool_is_a_write() {
        let call = |name: &str| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name}}).to_string();
        for read in ["frame_list", "collection_list", "develop_get", "photo_search", "frame_render", "history_list"] {
            assert!(!is_write(&call(read)), "{read} reads");
        }
        for write in ["stack_set", "photo_flag_set", "history_undo", "command_run", "library_sync_run", "mystery", "stack_name_set"] {
            assert!(is_write(&call(write)), "{write} writes");
        }
        assert!(!is_write(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#));
        assert!(is_write("not json"), "what cannot be read is treated as a write");
    }
}

#[cfg(test)]
mod list_tests {
    use super::first_sentence;

    #[test]
    fn first_sentence_skips_abbreviations() {
        assert_eq!(first_sentence("Does a thing. More."), "Does a thing");
        assert_eq!(first_sentence("Issues (e.g. 'soft') shown. More."), "Issues (e.g. 'soft') shown");
        assert_eq!(first_sentence("No full stop"), "No full stop");
    }

}
