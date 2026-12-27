/*
 * watch-tower
 * Copyright (C) 2026 Chris Tisdale
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 */

//! The endpoint through which later launches reach the running process: who
//! may create it, and connections that carry whole messages within a deadline.
//!
//! | | Linux | macOS | Windows |
//! | --- | --- | --- | --- |
//! | Endpoint | Abstract domain socket | Domain socket in a private directory | Message-mode named pipe |
//! | Only one server, because | Binding a name in use fails | Only the holder of a lock file may bind | `FILE_FLAG_FIRST_PIPE_INSTANCE` |
//! | Who can connect | Any local user, so both ends check | This user, by directory mode 0700 | This user, by security descriptor |
//!
//! Nothing above this module sees bytes that aren't a complete message. Every
//! message travels as a 4-byte little-endian length followed by that many
//! bytes. A socket needs the length to find where a message ends; a
//! message-mode pipe keeps messages apart itself, and the length is a check.
//! A connection that has returned an error is never used again.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(target_os = "macos")]
use macos as sys;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use unsupported as sys;
#[cfg(windows)]
use windows as sys;

use std::fmt;
use std::io;
use std::time::{Duration, Instant};

/// The size of the length in front of every message.
pub const HEADER_LEN: usize = 4;

/// The facts that decide which launches may share a process. Facts that don't
/// apply to this system are left empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeFacts {
    /// `wayland:` and the compositor socket's path, or `x11:` and the display
    /// without its screen number. Linux only.
    pub display: Vec<u8>,
    /// The target of `/proc/self/ns/mnt`. Linux only.
    pub mount_namespace: Vec<u8>,
    /// The effective and supplementary group IDs, sorted, without duplicates.
    /// Linux only.
    pub groups: Vec<u32>,
    /// The user's security identifier in its binary form. Windows only.
    pub windows_sid: Vec<u8>,
    /// The Terminal Services session. Windows only.
    pub windows_session: u32,
    /// Whether the process is elevated. Windows only.
    pub elevated: bool,
}

/// Reads the facts of this process that decide who may share it.
#[must_use]
pub fn scope_facts() -> ScopeFacts {
    sys::scope_facts()
}

/// Whether a window opened by this process can be seen: always on macOS and
/// Windows.
#[cfg(any(target_os = "macos", windows))]
#[must_use]
pub const fn has_display() -> bool {
    sys::has_display()
}

/// Whether a window opened by this process can be seen. Linux needs a display
/// server named in the environment; GPUI otherwise runs without showing
/// anything.
#[cfg(not(any(target_os = "macos", windows)))]
#[must_use]
pub fn has_display() -> bool {
    sys::has_display()
}

/// The name of an endpoint: the protocol's name and major version, such as
/// `watch-tower-v1`, and the hash of the scope as hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointName {
    /// The protocol's name and major version.
    pub protocol: String,
    /// The scope's hash.
    pub scope: String,
}

/// What [`bind`] found.
#[derive(Debug)]
pub enum Bind {
    /// This process now has the endpoint and listens on it.
    Bound(Listener),
    /// Another process has the endpoint: a server is already running.
    AlreadyRunning,
}

/// Creates the endpoint, which only one process can do at a time.
///
/// # Errors
/// Returns the error if the endpoint can't be created for another reason
/// than another server, so that no process can have it.
pub fn bind(name: &EndpointName) -> io::Result<Bind> {
    sys::bind(name)
}

/// A number that no other running process has, for tests to put in the names
/// of their endpoints, so that test runs at the same time don't meet.
///
/// The process keeps the number by holding an endpoint named after it. Later
/// processes use it again, so that endpoint files don't pile up on macOS.
///
/// # Errors
/// Returns the error if the endpoint can't be created.
#[cfg(any(test, feature = "test-support"))]
pub fn test_process_number() -> io::Result<u32> {
    use std::sync::{LazyLock, Mutex};
    static HELD: LazyLock<io::Result<(u32, Mutex<Listener>)>> = LazyLock::new(|| {
        let mut number = 0;
        loop {
            let name = EndpointName {
                protocol: "watch-tower-test".to_owned(),
                scope: format!("process-{number}"),
            };

            if let Bind::Bound(listener) = bind(&name)? {
                return Ok((number, Mutex::new(listener)));
            }

            number += 1;
        }
    });

    match &*HELD {
        Ok((number, _)) => Ok(*number),
        Err(err) => Err(io::Error::new(err.kind(), err.to_string())),
    }
}

/// The endpoint this process has bound.
#[derive(Debug)]
pub struct Listener(sys::Listener);

impl Listener {
    /// Waits for the next client.
    ///
    /// # Errors
    /// Returns the error if no connection could be accepted.
    pub fn accept(&mut self) -> io::Result<Connection> {
        self.0.accept().map(Connection)
    }

    /// Something that removes the endpoint's socket file, for the end of the
    /// process. Only macOS leaves a file; the other systems' endpoints go
    /// with the process.
    #[cfg(target_os = "macos")]
    #[must_use]
    pub fn closer(&self) -> Closer {
        Closer(self.0.closer())
    }
}

/// Removes the endpoint's socket file. See [`Listener::closer`].
#[cfg(target_os = "macos")]
#[derive(Debug, Clone)]
pub struct Closer(sys::Closer);

#[cfg(target_os = "macos")]
impl Closer {
    /// Removes the endpoint's socket file. Later clients find no server then,
    /// so call this only as the process ends.
    pub fn close(&self) {
        self.0.close();
    }
}

/// Why [`connect`] found no connection.
#[derive(Debug)]
pub enum ConnectError {
    /// No server has the endpoint, or nobody accepts connections on it.
    NoServer,
    /// The server didn't accept the connection in time.
    TimedOut,
    /// Anything else.
    Io(io::Error),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoServer => f.write_str("nobody is listening"),
            Self::TimedOut => f.write_str("the connection wasn't accepted in time"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ConnectError {}

/// Connects to the server of the endpoint.
///
/// # Errors
/// Returns [`ConnectError::NoServer`] if nobody listens, and the other variants
/// if a listener couldn't be reached by `deadline`.
pub fn connect(name: &EndpointName, deadline: Instant) -> Result<Connection, ConnectError> {
    sys::connect(name, deadline).map(Connection)
}

/// Why [`Connection::receive`] returned no message.
#[derive(Debug)]
pub enum ReceiveError {
    /// The peer closed the connection between messages.
    Closed,
    /// The connection ended inside a message.
    Truncated,
    /// The stated length is zero or above the limit, or a pipe message doesn't
    /// match its stated length.
    BadLength,
    /// The deadline passed before the whole message arrived.
    TimedOut,
    /// Anything else.
    Io(io::Error),
}

impl fmt::Display for ReceiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("the connection was closed"),
            Self::Truncated => f.write_str("the connection ended inside a message"),
            Self::BadLength => f.write_str("a message had a wrong length"),
            Self::TimedOut => f.write_str("a message didn't arrive in time"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ReceiveError {}

/// A connection between a client and the server.
#[derive(Debug)]
pub struct Connection(sys::Connection);

impl Connection {
    /// Passes one whole message to the system, or fails.
    ///
    /// # Errors
    /// Returns the error if the message is too large, the peer is gone, or the
    /// deadline passed; [`io::ErrorKind::TimedOut`] for the last.
    pub fn send(&self, message: &[u8], deadline: Instant) -> io::Result<()> {
        let frame = frame(message)?;
        self.0.send(&frame, deadline)
    }

    /// Returns exactly one whole message of at most `limit` bytes. `None` as
    /// the deadline waits for as long as the connection is open.
    ///
    /// # Errors
    /// Returns why there is no message. The connection must not be used after
    /// an error.
    pub fn receive(&self, limit: usize, deadline: Option<Instant>) -> Result<Vec<u8>, ReceiveError> {
        self.0.receive(limit, deadline)
    }

    /// Whether the process at the other end belongs to this user. On Windows
    /// a client checks the owner of the pipe, and the server relies on the
    /// pipe's security descriptor.
    ///
    /// # Errors
    /// Returns the error if the system can't say.
    pub fn peer_is_this_user(&self) -> io::Result<bool> {
        self.0.peer_is_this_user()
    }

    /// Lets the server take the foreground for the window it opens. Only a
    /// process that may take the foreground itself can pass that right on.
    /// Other systems have no such right to pass on.
    #[cfg(windows)]
    pub fn allow_foreground(&self) {
        self.0.allow_foreground();
    }
}

/// Puts the length in front of `message`.
fn frame(message: &[u8]) -> io::Result<Vec<u8>> {
    let len =
        u32::try_from(message.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "message too large"))?;

    let mut frame = Vec::with_capacity(HEADER_LEN + message.len());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(message);
    Ok(frame)
}

/// The length a header states, if it is allowed.
fn stated_len(header: [u8; HEADER_LEN], limit: usize) -> Result<usize, ReceiveError> {
    let len = usize::try_from(u32::from_le_bytes(header)).map_err(|_| ReceiveError::BadLength)?;
    if len == 0 || len > limit {
        return Err(ReceiveError::BadLength);
    }

    Ok(len)
}

/// The time left until `deadline`, or `None` if it has passed. A timeout of
/// zero means "no timeout" to some calls, so it is never returned.
fn time_left(deadline: Instant) -> Option<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    (!left.is_zero()).then_some(left)
}

fn timed_out() -> io::Error {
    io::Error::from(io::ErrorKind::TimedOut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{in_time, no_other_processes};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    pub(super) fn unique_name() -> EndpointName {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        EndpointName {
            protocol: "watch-tower-test".to_owned(),
            scope: format!(
                "platform-{}-{}",
                test_process_number().expect("process number"),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
        }
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    fn listen(name: &EndpointName) -> Listener {
        match bind(name).expect("bind the endpoint") {
            Bind::Bound(listener) => listener,
            Bind::AlreadyRunning => panic!("the endpoint is already bound"),
        }
    }

    #[test]
    fn a_header_states_the_length() {
        assert_eq!(frame(b"abc").unwrap(), [3, 0, 0, 0, b'a', b'b', b'c']);
        assert!(matches!(
            stated_len([0; 4], 10),
            Err(ReceiveError::BadLength)
        ));
        assert!(matches!(
            stated_len([11, 0, 0, 0], 10),
            Err(ReceiveError::BadLength)
        ));
        assert_eq!(stated_len([10, 0, 0, 0], 10).unwrap(), 10);
    }

    #[test]
    fn only_one_process_owns_the_endpoint() {
        let name = unique_name();
        let listener = listen(&name);
        assert!(matches!(bind(&name), Ok(Bind::AlreadyRunning)));
        drop(listener);
    }

    #[test]
    fn nobody_listens_on_an_unbound_endpoint() {
        assert!(matches!(
            connect(&unique_name(), soon()),
            Err(ConnectError::NoServer)
        ));
    }

    #[test]
    fn whole_messages_travel_both_ways() {
        let name = unique_name();
        let mut listener = listen(&name);
        let server = thread::spawn(move || {
            let connection = listener.accept().expect("accept");
            assert!(connection.peer_is_this_user().expect("peer"));
            let first = connection.receive(1 << 20, Some(soon())).expect("first");
            let second = connection.receive(1 << 20, Some(soon())).expect("second");
            connection
                .send(&[first.len().to_le_bytes()[0]], soon())
                .expect("reply");

            assert!(matches!(
                connection.receive(16, Some(soon())),
                Err(ReceiveError::Closed)
            ));

            second
        });

        let client = connect(&name, soon()).expect("connect");
        assert!(client.peer_is_this_user().expect("peer"));
        let large: Vec<u8> = (0..1_000_000_u32).map(|n| n.to_le_bytes()[0]).collect();
        client.send(b"hello", soon()).expect("send");
        client.send(&large, soon()).expect("send large");
        assert_eq!(client.receive(16, Some(soon())).expect("reply"), [5]);
        drop(client);
        assert_eq!(
            in_time(move || server.join().expect("server")).expect("ends in time"),
            large
        );
    }

    #[test]
    fn a_message_above_the_limit_is_refused() {
        let name = unique_name();
        let mut listener = listen(&name);
        let server = thread::spawn(move || {
            let connection = listener.accept().expect("accept");
            connection.receive(4, Some(soon()))
        });

        let client = connect(&name, soon()).expect("connect");
        client.send(b"too long", soon()).expect("send");
        assert!(matches!(
            in_time(move || server.join().expect("server")).expect("ends in time"),
            Err(ReceiveError::BadLength)
        ));
    }

    #[test]
    fn a_message_that_doesnt_arrive_times_out() {
        let name = unique_name();
        let mut listener = listen(&name);
        let server = thread::spawn(move || {
            let connection = listener.accept().expect("accept");
            connection.receive(16, Some(Instant::now() + Duration::from_millis(100)))
        });

        let client = connect(&name, soon()).expect("connect");
        assert!(matches!(
            in_time(move || server.join().expect("server")).expect("ends in time"),
            Err(ReceiveError::TimedOut)
        ));

        drop(client);
    }

    #[test]
    fn the_endpoint_is_free_again_after_its_server_ends() {
        let _guard = no_other_processes();
        let name = unique_name();
        let listener = listen(&name);
        drop(listener);
        let _again = listen(&name);
    }
}
