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

//! Whole messages over a stream socket, shared by Linux and macOS.
//!
//! A stream socket delivers every byte once and in order, but what the sender
//! wrote in one call means nothing to the receiver: one write can arrive in
//! many reads, and two writes in one. The length in front of each message
//! restores the boundary. The deadline covers the whole message, so the
//! timeout is set to the time left before every call; `read_exact` and
//! `write_all` would apply it to each call instead.

use super::{HEADER_LEN, ReceiveError, stated_len, time_left, timed_out};
use std::io::{self, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::time::Instant;

/// One end of a connection.
#[derive(Debug)]
pub struct Connection {
    stream: UnixStream,
}

impl Connection {
    pub const fn new(stream: UnixStream) -> Self {
        Self { stream }
    }

    pub const fn stream(&self) -> &UnixStream {
        &self.stream
    }

    /// Writes all of `frame`, repeating the write with the rest for as long as
    /// the system accepts only part of it.
    pub fn send(&self, frame: &[u8], deadline: Instant) -> io::Result<()> {
        let mut rest = frame;
        while !rest.is_empty() {
            let left = time_left(deadline).ok_or_else(timed_out)?;
            set_timeout(UnixStream::set_write_timeout, &self.stream, Some(left))?;
            match (&self.stream).write(rest) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
                Ok(written) => rest = rest.get(written..).unwrap_or_default(),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) if is_timeout(&err) => return Err(timed_out()),
                // `EPIPE` once the peer is gone. Rust ignores `SIGPIPE`.
                Err(err) => return Err(err),
            }
        }

        Ok(())
    }

    pub fn receive(&self, limit: usize, deadline: Option<Instant>) -> Result<Vec<u8>, ReceiveError> {
        let mut header = [0; HEADER_LEN];
        self.fill(&mut header, deadline, true)?;
        let len = stated_len(header, limit)?;
        let mut message = vec![0; len];
        self.fill(&mut message, deadline, false)?;
        Ok(message)
    }

    /// Reads until `buf` is full, never asking for more bytes than are missing,
    /// so that nothing of a later message is taken. A read of 0 bytes before
    /// the first byte of a message is a normal end; anywhere later it means
    /// the message was cut off.
    fn fill(&self, buf: &mut [u8], deadline: Option<Instant>, starts_message: bool) -> Result<(), ReceiveError> {
        let mut filled = 0;
        while filled < buf.len() {
            let timeout = match deadline {
                Some(deadline) => Some(time_left(deadline).ok_or(ReceiveError::TimedOut)?),
                None => None,
            };

            set_timeout(UnixStream::set_read_timeout, &self.stream, timeout).map_err(ReceiveError::Io)?;
            let Some(missing) = buf.get_mut(filled..) else {
                break;
            };

            match (&self.stream).read(missing) {
                Ok(0) if filled == 0 && starts_message => return Err(ReceiveError::Closed),
                Ok(0) => return Err(ReceiveError::Truncated),
                Ok(read) => filled += read,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) if is_timeout(&err) => return Err(ReceiveError::TimedOut),
                Err(err) if err.kind() == io::ErrorKind::ConnectionReset && filled == 0 && starts_message => {
                    return Err(ReceiveError::Closed);
                }
                Err(err) if err.kind() == io::ErrorKind::ConnectionReset => return Err(ReceiveError::Truncated),
                Err(err) => return Err(ReceiveError::Io(err)),
            }
        }

        Ok(())
    }
}

/// Sets a timeout. macOS refuses with `EINVAL` once the peer has closed the
/// connection; the read or write that follows then reports that at once.
fn set_timeout(
    set: fn(&UnixStream, Option<std::time::Duration>) -> io::Result<()>,
    stream: &UnixStream,
    timeout: Option<std::time::Duration>,
) -> io::Result<()> {
    match set(stream, timeout) {
        Err(err) if err.kind() == io::ErrorKind::InvalidInput => Ok(()),
        result => result,
    }
}

/// Unix reports an expired timeout as `EWOULDBLOCK`.
fn is_timeout(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// The effective user ID of this process.
pub fn this_user() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::in_time;
    use std::time::Duration;

    fn pair() -> (Connection, UnixStream) {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        (Connection::new(ours), theirs)
    }

    fn soon() -> Option<Instant> {
        Instant::now().checked_add(Duration::from_secs(5))
    }

    #[test]
    fn a_message_written_one_byte_at_a_time_arrives_whole() {
        let (connection, mut peer) = pair();
        let writer = std::thread::spawn(move || {
            for byte in [3, 0, 0, 0, b'a', b'b', b'c'] {
                peer.write_all(&[byte]).expect("write");
                std::thread::sleep(Duration::from_millis(5));
            }

            peer
        });

        assert_eq!(connection.receive(16, soon()).expect("message"), b"abc");
        in_time(move || writer.join())
            .expect("ends in time")
            .expect("the writer");
    }

    #[test]
    fn two_messages_written_at_once_are_read_apart() {
        let (connection, mut peer) = pair();
        peer.write_all(&[1, 0, 0, 0, b'a', 2, 0, 0, 0, b'b', b'c'])
            .expect("write");

        assert_eq!(connection.receive(16, soon()).expect("first"), b"a");
        assert_eq!(connection.receive(16, soon()).expect("second"), b"bc");
    }

    #[test]
    fn a_message_cut_off_anywhere_is_truncated() {
        let whole = [3, 0, 0, 0, b'a', b'b', b'c'];
        for cut in 0..whole.len() {
            let (connection, mut peer) = pair();
            peer.write_all(&whole[..cut]).expect("write");
            drop(peer);
            let result = connection.receive(16, soon());
            if cut == 0 {
                assert!(
                    matches!(result, Err(ReceiveError::Closed)),
                    "{cut}: {result:?}"
                );
            } else {
                assert!(
                    matches!(result, Err(ReceiveError::Truncated)),
                    "{cut}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn a_slow_sender_runs_out_of_time_for_the_whole_message() {
        let (connection, mut peer) = pair();
        let writer = std::thread::spawn(move || {
            for byte in [8, 0, 0, 0, 1, 2, 3, 4] {
                if peer.write_all(&[byte]).is_err() {
                    break;
                }

                std::thread::sleep(Duration::from_millis(60));
            }
        });

        let deadline = Some(Instant::now() + Duration::from_millis(200));
        assert!(matches!(
            connection.receive(16, deadline),
            Err(ReceiveError::TimedOut)
        ));

        drop(connection);
        in_time(move || writer.join())
            .expect("ends in time")
            .expect("the writer");
    }
}
