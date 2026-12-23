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

//! A domain socket in a directory of this user, and a lock file beside it.
//!
//! macOS has no abstract sockets, so a crash leaves the socket's file behind,
//! and the leftover must be removed before the path can be bound again.
//! Without a lock, two launches can both find a dead socket: the first removes
//! it and listens, and the second then removes the first one's live socket.
//! Only the holder of `<scope>.lock` may therefore remove and bind
//! `<scope>.sock`. The lock is released when the process ends, for any reason.
//!
//! The directory is under `_CS_DARWIN_USER_DIR`, not `$TMPDIR`, as macOS
//! removes files there that haven't been used for three days.

use super::unix::{self, this_user};
use super::{Bind, ConnectError, EndpointName, ReceiveError, ScopeFacts};
use crate::error_field;
use std::ffi::{CStr, OsStr};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::os::unix::io::AsRawFd as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tracing::debug;

pub fn scope_facts() -> ScopeFacts {
    ScopeFacts::default()
}

pub const fn has_display() -> bool {
    true
}

#[derive(Debug)]
pub struct Listener {
    listener: UnixListener,
    closer: Closer,
}

/// Holds the lock for as long as the process lives.
#[derive(Debug, Clone)]
pub struct Closer {
    socket: PathBuf,
    _lock: Arc<File>,
}

impl Closer {
    pub fn close(&self) {
        if let Err(err) = fs::remove_file(&self.socket) {
            debug!(
                error = error_field(&err),
                "Couldn't remove the endpoint's socket"
            );
        }
    }
}

impl Listener {
    pub fn accept(&self) -> io::Result<Connection> {
        let (stream, _) = self.listener.accept()?;
        Ok(Connection(unix::Connection::new(stream)))
    }

    pub fn closer(&self) -> Closer {
        self.closer.clone()
    }
}

#[derive(Debug)]
pub struct Connection(unix::Connection);

impl Connection {
    pub fn send(&self, frame: &[u8], deadline: Instant) -> io::Result<()> {
        self.0.send(frame, deadline)
    }

    pub fn receive(&self, limit: usize, deadline: Option<Instant>) -> Result<Vec<u8>, ReceiveError> {
        self.0.receive(limit, deadline)
    }

    pub fn peer_is_this_user(&self) -> io::Result<bool> {
        Ok(peer_user(self.0.stream())? == this_user())
    }
}

#[expect(unsafe_code, reason = "the peer's user is only reachable through libc")]
fn peer_user(stream: &UnixStream) -> io::Result<libc::uid_t> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: the descriptor is open, and both pointers are to local values.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &raw mut uid, &raw mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

/// `<_CS_DARWIN_USER_DIR>/<protocol>`, such as
/// `/var/folders/xy/…/0/watch-tower-v1`.
fn directory(protocol: &str) -> io::Result<PathBuf> {
    Ok(user_dir()?.join(protocol))
}

/// The user's directory. `confstr` asks a system service for it, which takes
/// about a millisecond, a noticeable part of a launch. `TMPDIR` is normally
/// its sibling `…/T/`, so that is tried first, and only a directory of this
/// user under `/var/folders` is taken from it.
fn user_dir() -> io::Result<PathBuf> {
    user_dir_from_tmpdir().map_or_else(confstr_user_dir, Ok)
}

fn user_dir_from_tmpdir() -> Option<PathBuf> {
    let tmp = PathBuf::from(std::env::var_os("TMPDIR")?);
    if tmp.file_name()? != "T" {
        return None;
    }
    let parent = tmp.parent()?;
    if !(parent.starts_with("/var/folders") || parent.starts_with("/private/var/folders")) {
        return None;
    }
    let dir = parent.join("0");
    let metadata = fs::symlink_metadata(&dir).ok()?;
    (metadata.is_dir() && metadata.uid() == this_user()).then_some(dir)
}

#[expect(
    unsafe_code,
    reason = "the user's directory is only reachable through libc"
)]
fn confstr_user_dir() -> io::Result<PathBuf> {
    let mut buf = vec![0_u8; 1024];
    // SAFETY: the buffer is writable for its whole length.
    let needed = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if needed == 0 || needed > buf.len() {
        return Err(io::Error::other(
            "the user's temporary directory is unknown",
        ));
    }
    let dir = CStr::from_bytes_until_nul(&buf).map_err(io::Error::other)?;
    Ok(PathBuf::from(OsStr::from_bytes(dir.to_bytes())))
}

/// Creates the directory with mode 0700 if it is missing, and checks, without
/// following a link, that it is a directory of this user with that mode.
fn private_directory(dir: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    let metadata = fs::symlink_metadata(dir)?;
    let mode = metadata.permissions().mode() & 0o777;
    if !metadata.is_dir() || metadata.uid() != this_user() || mode != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} isn't a private directory of this user", dir.display()),
        ));
    }
    Ok(())
}

fn paths(name: &EndpointName) -> io::Result<(PathBuf, PathBuf)> {
    let dir = directory(&name.protocol)?;
    Ok((
        dir.join(format!("{}.lock", name.scope)),
        dir.join(format!("{}.sock", name.scope)),
    ))
}

pub fn bind(name: &EndpointName) -> io::Result<Bind> {
    let (lock_path, socket) = paths(name)?;
    if let Some(dir) = lock_path.parent() {
        private_directory(dir)?;
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Bind::AlreadyRunning),
        Err(TryLockError::Error(err)) => return Err(err),
    }
    // Only the holder of the lock may do this, so the socket is a leftover.
    match fs::remove_file(&socket) {
        Ok(()) => debug!(socket = %socket.display(), "Removed the socket of an earlier server"),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let listener = UnixListener::bind(&socket)?;
    Ok(Bind::Bound(super::Listener(Listener {
        listener,
        closer: Closer {
            socket,
            _lock: Arc::new(lock),
        },
    })))
}

/// macOS refuses a connection when nobody listens, and also when the queue of
/// a busy server is full. The two can't be told apart, and needn't be: the
/// client starts another server, which finds the lock taken and ends.
pub fn connect(name: &EndpointName, deadline: Instant) -> Result<Connection, ConnectError> {
    let (_, socket) = paths(name).map_err(ConnectError::Io)?;
    if Instant::now() >= deadline {
        return Err(ConnectError::TimedOut);
    }
    match UnixStream::connect(&socket) {
        Ok(stream) => Ok(Connection(unix::Connection::new(stream))),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Err(ConnectError::NoServer)
        }
        Err(err) => Err(ConnectError::Io(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::no_other_processes;

    #[test]
    fn the_directory_is_private_and_not_in_tmpdir() {
        let dir = directory("watch-tower-test").expect("directory");
        assert!(dir.ends_with("watch-tower-test"), "{}", dir.display());
        assert!(dir.as_os_str().len() < 80, "{}", dir.display());
        private_directory(&dir).expect("private");
    }

    #[test]
    fn tmpdir_gives_the_same_directory_as_confstr() {
        let from_confstr = confstr_user_dir().expect("confstr");
        // Unset when the tests run with another TMPDIR, which is then skipped.
        if let Some(from_tmpdir) = user_dir_from_tmpdir() {
            assert_eq!(
                fs::canonicalize(from_tmpdir).expect("canonical"),
                fs::canonicalize(from_confstr).expect("canonical")
            );
        }
    }

    #[test]
    fn a_directory_with_another_mode_is_refused() {
        let tmp = tempfile::tempdir().expect("temporary folder");
        let dir = tmp.path().join("open");
        fs::DirBuilder::new()
            .mode(0o755)
            .create(&dir)
            .expect("create");
        assert!(private_directory(&dir).is_err());
        let link = tmp.path().join("link");
        let target = tmp.path().join("target");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&target)
            .expect("create");
        std::os::unix::fs::symlink(&target, &link).expect("link");
        assert!(private_directory(&link).is_err(), "a link isn't followed");
    }

    #[test]
    fn a_leftover_socket_is_replaced() {
        let _guard = no_other_processes();
        let name = EndpointName {
            protocol: "watch-tower-test".to_owned(),
            scope: "leftover".to_owned(),
        };
        let (_, socket) = paths(&name).expect("paths");
        if let Some(dir) = socket.parent() {
            private_directory(dir).expect("private");
        }
        drop(UnixListener::bind(&socket).expect("leftover"));
        assert!(matches!(
            connect(&name, Instant::now() + std::time::Duration::from_secs(1)),
            Err(ConnectError::NoServer)
        ));
        let Bind::Bound(listener) = bind(&name).expect("bind") else {
            panic!("already running");
        };
        assert!(connect(&name, Instant::now() + std::time::Duration::from_secs(1)).is_ok());
        listener.closer().close();
    }
}
