//! The MCP named pipe's security and limits (#394).
//!
//! The pipe is the app's one door for Claude sessions, and a session has a shell. So: only this user (and SYSTEM) may open
//! it ([`sddl_for`]); the first instance is made with `FILE_FLAG_FIRST_PIPE_INSTANCE`, so a process that already holds the
//! name is found out instead of joined; a line longer than [`MAX_LINE`] ends the connection; and a connection that has sent
//! nothing, with no call running, for [`IDLE_LIMIT`] is closed (the connection's reader does that: [`PipeReader`]). The relay, for its part, checks who answers (crates/mcp-proxy).

use std::io::{self, BufRead};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The longest request line the app reads. Tool arguments are small; a frame-sized line is not a request.
pub const MAX_LINE: usize = 1 << 20;

/// How long a connection may sit with nothing sent and nothing running before the app closes it. The relay reconnects on
/// its next request (`forward` retries once with a fresh connection), so a closed idle connection costs nothing.
pub const IDLE_LIMIT: Duration = Duration::from_secs(10 * 60);

/// The access list for the pipe: full access for the user whose SID is given, and for SYSTEM; nobody else, and nothing
/// inherited.
pub fn sddl_for(sid: &str) -> String {
    format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)")
}

/// Lines of `reader`, each at most `max` bytes (the line end excluded). A longer line is an `InvalidData` error, found
/// after reading no more than `max` bytes and one buffer, so a client cannot make the app buffer without end. The iterator
/// ends after any error.
pub fn capped_lines<R: BufRead>(mut reader: R, max: usize) -> impl Iterator<Item = io::Result<String>> {
    let mut ended = false;
    let too_long = move || io::Error::new(io::ErrorKind::InvalidData, format!("a request line longer than {max} bytes"));
    std::iter::from_fn(move || {
        if ended {
            return None;
        }
        let mut line: Vec<u8> = Vec::new();
        loop {
            let (complete, used) = {
                let buf = match reader.fill_buf() {
                    Ok(b) => b,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        ended = true;
                        return Some(Err(e));
                    }
                };
                if buf.is_empty() {
                    ended = true;
                    if line.is_empty() {
                        return None;
                    }
                    break;
                }
                match buf.iter().position(|&b| b == b'\n') {
                    Some(i) => {
                        line.extend_from_slice(&buf[..i]);
                        (true, i + 1)
                    }
                    None => {
                        line.extend_from_slice(buf);
                        (false, buf.len())
                    }
                }
            };
            reader.consume(used);
            if line.len() > max + 1 {
                ended = true;
                return Some(Err(too_long()));
            }
            if complete {
                break;
            }
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.len() > max {
            ended = true;
            return Some(Err(too_long()));
        }
        Some(String::from_utf8(line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)))
    })
}

/// What a connection has been doing, for the idle timeout: when the client last sent something, and how many of its calls
/// are still running (a long call is not an idle connection).
pub struct Idle {
    last: Mutex<Instant>,
    busy: AtomicUsize,
}

impl Idle {
    pub fn new() -> Idle {
        Idle { last: Mutex::new(Instant::now()), busy: AtomicUsize::new(0) }
    }

    /// The client sent something.
    pub fn touch(&self) {
        *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
    }

    /// A call started.
    pub fn call_started(&self) {
        self.busy.fetch_add(1, Ordering::SeqCst);
    }

    /// A call ended; the connection counts as active from now.
    pub fn call_ended(&self) {
        self.touch();
        self.busy.fetch_sub(1, Ordering::SeqCst);
    }

    /// Nothing sent for `limit` and nothing running.
    pub fn expired(&self, limit: Duration) -> bool {
        self.busy.load(Ordering::SeqCst) == 0 && self.last.lock().unwrap_or_else(|p| p.into_inner()).elapsed() >= limit
    }
}

#[cfg(windows)]
pub use win::{create_instance, current_user_sid, PipeReader};

#[cfg(windows)]
mod win {
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::windows::io::AsRawHandle;
    use std::time::Duration;

    use windows::core::{BOOL, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL, INVALID_HANDLE_VALUE};
    use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW};
    use windows::Win32::Security::{GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PeekNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{sddl_for, Idle};

    fn other(e: windows::core::Error) -> io::Error {
        io::Error::other(e.to_string())
    }

    /// The SID of the user this process runs as, as an SDDL string (`S-1-5-21-...`).
    pub fn current_user_sid() -> io::Result<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(other)?;
            let mut buf = vec![0u8; 512];
            let mut needed = 0u32;
            let got = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as _), buf.len() as u32, &mut needed);
            let _ = CloseHandle(token);
            got.map_err(other)?;
            let sid = (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid;
            let mut text = PWSTR::null();
            ConvertSidToStringSidW(sid, &mut text).map_err(other)?;
            let s = text.to_string().map_err(|e| io::Error::other(e.to_string()));
            let _ = LocalFree(Some(HLOCAL(text.0 as _)));
            s
        }
    }

    /// One instance of the pipe `name`, open to this user and SYSTEM only. `first` makes it the first instance of the name:
    /// the call fails (access denied) if any process already has one.
    pub fn create_instance(name: &str, first: bool) -> io::Result<HANDLE> {
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let (name, sddl) = (wide(name), wide(&sddl_for(&current_user_sid()?)));
        unsafe {
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), 1, &mut descriptor, None).map_err(other)?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: BOOL(0),
            };
            let open_mode = if first { PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_DUPLEX };
            let handle = CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                open_mode,
                // Local relays only; the pipe is never meant to be reached over SMB.
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                Some(&attributes),
            );
            let failure = io::Error::last_os_error();
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            if handle == INVALID_HANDLE_VALUE {
                return Err(failure);
            }
            Ok(handle)
        }
    }

    /// Reads a pipe without ever sitting in a blocking read. On Windows a read that is waiting on a pipe handle holds up
    /// every write on the same handle (a duplicate shares it), so a loop blocked in `read` would hold up the reply a call
    /// thread is writing, and a relay waiting on a reply would hold up the `notifications/cancelled` meant for it. This
    /// reader asks first how many bytes are waiting (`PeekNamedPipe`, which returns at once) and reads only those, napping
    /// 1 ms and then up to 20 ms between looks. A pipe the other end has closed reads as the end of input. With `idle` set
    /// it also ends the connection (`TimedOut`) once [`Idle::expired`] says the client has gone quiet for the limit.
    pub struct PipeReader<'a> {
        file: &'a File,
        idle: Option<(&'a super::Idle, Duration)>,
    }

    impl<'a> PipeReader<'a> {
        pub fn new(file: &'a File, idle: Option<(&'a super::Idle, Duration)>) -> PipeReader<'a> {
            PipeReader { file, idle }
        }
    }

    impl Read for PipeReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut nap = Duration::from_millis(1);
            loop {
                let mut waiting = 0u32;
                let peeked = unsafe { PeekNamedPipe(HANDLE(self.file.as_raw_handle() as _), None, 0, None, Some(&mut waiting), None) };
                if peeked.is_err() {
                    return Ok(0); // the other end is gone
                }
                if waiting > 0 {
                    return (&*self.file).read(buf);
                }
                if let Some((idle, limit)) = self.idle {
                    if idle.expired(limit) {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, format!("idle for {} s", limit.as_secs())));
                    }
                }
                std::thread::sleep(nap);
                nap = (nap * 2).min(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn the_access_list_names_the_user_and_system_only() {
        assert_eq!(sddl_for("S-1-5-21-1-2-3-1001"), "D:P(A;;FA;;;S-1-5-21-1-2-3-1001)(A;;FA;;;SY)");
    }

    #[test]
    fn a_line_over_the_cap_is_an_error_and_a_client_cannot_make_the_app_buffer_without_end() {
        // A client that sends and sends and never ends the line: the read stops at the cap instead of waiting for the end.
        let endless = io::BufReader::new(io::Read::take(io::repeat(b'x'), 8 << 20));
        let mut lines = capped_lines(endless, 1024);
        assert_eq!(lines.next().unwrap().unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(lines.next().is_none(), "nothing more after an error");
        let ok: Vec<String> = capped_lines(Cursor::new(b"one\r\ntwo\n\nlast".to_vec()), 16).map(Result::unwrap).collect();
        assert_eq!(ok, ["one", "two", "", "last"]);
        let exact: Vec<String> = capped_lines(Cursor::new(format!("{}\r\n", "y".repeat(16)).into_bytes()), 16).map(Result::unwrap).collect();
        assert_eq!(exact.len(), 1, "a line exactly at the cap is allowed");
        let over = capped_lines(Cursor::new(format!("{}\nnext\n", "z".repeat(17)).into_bytes()), 16).next().unwrap();
        assert!(over.is_err(), "one byte over the cap is not");
        assert!(capped_lines(Cursor::new(vec![0xff, b'\n']), 16).next().unwrap().is_err(), "not text");
    }

    #[test]
    fn idle_means_nothing_sent_and_nothing_running() {
        let idle = Idle::new();
        assert!(!idle.expired(Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(60));
        assert!(idle.expired(Duration::from_millis(30)), "quiet for longer than the limit");
        idle.touch();
        assert!(!idle.expired(Duration::from_millis(30)), "the client just sent something");
        std::thread::sleep(Duration::from_millis(60));
        idle.call_started();
        assert!(!idle.expired(Duration::from_millis(30)), "a call is running");
        idle.call_ended();
        assert!(!idle.expired(Duration::from_millis(30)), "ending a call counts as activity");
    }

    #[cfg(windows)]
    fn test_pipe(tag: &str) -> String {
        format!(r"\\.\pipe\storylight-mcp-test-{tag}-{}", std::process::id())
    }

    /// The first instance of a name that someone already holds cannot be made.
    #[cfg(windows)]
    #[test]
    fn the_first_instance_of_a_taken_name_is_refused() {
        use windows::Win32::Foundation::CloseHandle;
        let name = test_pipe("taken");
        let squatter = create_instance(&name, false).expect("a name nobody holds");
        let e = create_instance(&name, true).expect_err("the name is taken");
        assert_eq!(e.raw_os_error(), Some(5), "access denied: {e}");
        let again = create_instance(&name, false).expect("later instances need no flag");
        unsafe {
            let _ = CloseHandle(again);
            let _ = CloseHandle(squatter);
        }
        let free = create_instance(&name, true).expect("a free name takes a first instance");
        unsafe {
            let _ = CloseHandle(free);
        }
    }

    /// The pipe the app makes carries exactly the access list from [`sddl_for`] for this user, read back from the pipe.
    #[cfg(windows)]
    #[test]
    fn the_pipe_carries_only_the_users_and_systems_access() {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::{CloseHandle, LocalFree, HLOCAL};
        use windows::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
        use windows::Win32::Security::{GetKernelObjectSecurity, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
        let name = test_pipe("dacl");
        let h = create_instance(&name, true).unwrap();
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
        let mut buf = vec![0u8; 1024];
        let mut needed = 0u32;
        unsafe {
            GetKernelObjectSecurity(h, DACL_SECURITY_INFORMATION.0, Some(PSECURITY_DESCRIPTOR(buf.as_mut_ptr() as _)), buf.len() as u32, &mut needed).unwrap();
            let mut s = PWSTR::null();
            ConvertSecurityDescriptorToStringSecurityDescriptorW(PSECURITY_DESCRIPTOR(buf.as_mut_ptr() as _), 1, DACL_SECURITY_INFORMATION, &mut s, None).unwrap();
            let got = s.to_string().unwrap();
            let _ = LocalFree(Some(HLOCAL(s.0 as _)));
            let _ = CloseHandle(h);
            assert_eq!(got, sddl_for(&sid));
        }
    }

    /// A reply written while the reader waits for the next line must not be held up by that wait: the read half of a pipe
    /// handle does not block the write half.
    #[cfg(windows)]
    #[test]
    fn a_write_is_not_held_up_by_a_read_that_is_waiting() {
        use std::io::{BufRead, Write};
        use std::os::windows::io::FromRawHandle;
        use windows::Win32::System::Pipes::ConnectNamedPipe;
        let name = test_pipe("duplex");
        let raw = create_instance(&name, true).unwrap().0 as isize;
        let server = std::thread::spawn(move || {
            let h = windows::Win32::Foundation::HANDLE(raw as _);
            let _ = unsafe { ConnectNamedPipe(h, None) };
            let file = unsafe { std::fs::File::from_raw_handle(h.0 as _) };
            let mut writer = file.try_clone().unwrap();
            // This thread sits in the reader, as the connection's loop does; the reply is written from another.
            let line = std::thread::scope(|s| {
                let wait = s.spawn(|| {
                    let mut line = String::new();
                    std::io::BufReader::new(PipeReader::new(&file, None)).read_line(&mut line).unwrap();
                    line
                });
                std::thread::sleep(Duration::from_millis(300));
                writer.write_all(b"reply\n").unwrap();
                wait.join().unwrap()
            });
            assert_eq!(line, "next\n");
        });
        let mut client = std::io::BufReader::new(std::fs::OpenOptions::new().read(true).write(true).open(&name).unwrap());
        let mut line = String::new();
        client.read_line(&mut line).unwrap();
        assert_eq!(line, "reply\n");
        client.get_mut().write_all(b"next\n").unwrap();
        server.join().unwrap();
    }
}
