//! The assistant's outstanding calls (#985, docs/design/work-scheduling.md §11.2, place 4).
//!
//! A tool call from an assistant is a request that someone is waiting on. The MCP server notes each one here while it runs, so the health
//! sample can say how many there are (logged only for now: A2 is the shadow step). A call that has been outstanding for more than
//! [`DROP_AFTER`] is not counted (the client has timed out, whatever the server still does), and a connection that closes drops all of
//! its calls at once.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A call older than this is not counted: the assistant's own client gives up on a call after about this long.
pub const DROP_AFTER: Duration = Duration::from_secs(30);

struct Call {
    token: u64,
    conn: u64,
    since: Instant,
}

static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn calls() -> std::sync::MutexGuard<'static, Vec<Call>> {
    CALLS.lock().unwrap_or_else(|p| p.into_inner())
}

/// A new connection's id, for [`begin`] and [`end_conn`].
pub fn new_conn() -> u64 {
    NEXT.fetch_add(1, Relaxed)
}

/// One call in flight; dropping it (the call ended, however) takes it off the list.
pub struct Guard {
    token: u64,
}

/// Note a call of connection `conn` starting now.
pub fn begin(conn: u64) -> Guard {
    begin_at(conn, Instant::now())
}

pub fn begin_at(conn: u64, now: Instant) -> Guard {
    let token = NEXT.fetch_add(1, Relaxed);
    calls().push(Call { token, conn, since: now });
    Guard { token }
}

impl Drop for Guard {
    fn drop(&mut self) {
        calls().retain(|c| c.token != self.token);
    }
}

/// The connection closed: none of its calls is outstanding any more.
pub fn end_conn(conn: u64) {
    calls().retain(|c| c.conn != conn);
}

/// How many calls are outstanding at `now`: those that began no more than [`DROP_AFTER`] ago.
pub fn outstanding_at(now: Instant) -> usize {
    calls().iter().filter(|c| now.saturating_duration_since(c.since) <= DROP_AFTER).count()
}

/// [`outstanding_at`] now.
pub fn outstanding() -> usize {
    outstanding_at(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests share the list: each takes its own connection ids and counts only through them.
    fn mine(conn: u64, now: Instant) -> usize {
        calls().iter().filter(|c| c.conn == conn && now.saturating_duration_since(c.since) <= DROP_AFTER).count()
    }

    #[test]
    fn a_call_is_outstanding_until_it_ends() {
        let conn = new_conn();
        let t0 = Instant::now();
        let a = begin_at(conn, t0);
        let b = begin_at(conn, t0);
        assert_eq!(mine(conn, t0), 2);
        assert!(outstanding_at(t0) >= 2);
        drop(a);
        assert_eq!(mine(conn, t0), 1, "one ended");
        drop(b);
        assert_eq!(mine(conn, t0), 0);
    }

    #[test]
    fn a_call_older_than_thirty_seconds_is_not_counted() {
        let conn = new_conn();
        let t0 = Instant::now();
        let _g = begin_at(conn, t0);
        let before = outstanding_at(t0);
        let later = outstanding_at(t0 + DROP_AFTER + Duration::from_secs(1));
        assert!(before > later, "the old call drops out of the count ({before} then {later})");
        assert!(outstanding_at(t0 + DROP_AFTER) >= 1, "exactly thirty seconds is not over it");
    }

    #[test]
    fn a_closed_connection_drops_only_its_own_calls() {
        let (gone, stays) = (new_conn(), new_conn());
        let t0 = Instant::now();
        let _a = begin_at(gone, t0);
        let _b = begin_at(gone, t0);
        let _c = begin_at(stays, t0);
        end_conn(gone);
        assert_eq!(mine(gone, t0), 0);
        assert_eq!(mine(stays, t0), 1);
    }
}
