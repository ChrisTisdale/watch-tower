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

//! An abstract domain socket, `<protocol>-<uid>-<scope>`.
//!
//! Binding a name that is in use fails, and the kernel frees the name when the
//! process ends for any reason, so there is nothing to clean up and no lock.
//! An abstract socket has no file permissions, though: any local user in the
//! same network namespace can connect to it or take its name first. Both ends
//! therefore compare the peer's user with their own before they send or read
//! anything.

use super::unix::{self, this_user};
use super::{Bind, ConnectError, EndpointName, ReceiveError, ScopeFacts, time_left};
use std::env;
use std::ffi::OsString;
use std::io;
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Instant;

pub fn scope_facts() -> ScopeFacts {
    ScopeFacts {
        display: display(),
        mount_namespace: std::fs::read_link("/proc/self/ns/mnt")
            .map_or_else(|_| Vec::new(), |target| target.into_os_string().into_vec()),
        groups: groups(),
        ..ScopeFacts::default()
    }
}

fn non_empty(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

pub fn has_display() -> bool {
    non_empty("WAYLAND_DISPLAY").is_some() || non_empty("DISPLAY").is_some()
}

pub fn is_wayland() -> bool {
    non_empty("WAYLAND_DISPLAY").is_some()
}

/// The display GPUI would use: Wayland's socket first, as GPUI tries it first.
fn display() -> Vec<u8> {
    if let Some(wayland) = non_empty("WAYLAND_DISPLAY") {
        let path = PathBuf::from(&wayland);
        let path = if path.is_absolute() {
            path
        } else {
            non_empty("XDG_RUNTIME_DIR").map_or_else(|| path.clone(), |dir| PathBuf::from(dir).join(&path))
        };
        let mut display = b"wayland:".to_vec();
        display.extend(path.into_os_string().into_vec());
        return display;
    }
    non_empty("DISPLAY").map_or_else(Vec::new, |x11| {
        let mut display = b"x11:".to_vec();
        display.extend(x11_display(&x11.into_vec()));
        display
    })
}

/// `host:1.0` without its screen number: `host:1`.
fn x11_display(display: &[u8]) -> &[u8] {
    let Some(colon) = display.iter().rposition(|&byte| byte == b':') else {
        return display;
    };
    let number = display.get(colon..).unwrap_or_default();
    number
        .iter()
        .position(|&byte| byte == b'.')
        .map_or(display, |dot| display.get(..colon + dot).unwrap_or(display))
}

/// A process keeps the groups it started with, so after `newgrp adm` a launch
/// must not reach an older process that can't read the same files.
fn groups() -> Vec<u32> {
    let mut groups: Vec<u32> = rustix::process::getgroups()
        .unwrap_or_default()
        .into_iter()
        .map(rustix::process::Gid::as_raw)
        .collect();
    groups.push(rustix::process::getegid().as_raw());
    groups.sort_unstable();
    groups.dedup();
    groups
}

fn abstract_name(name: &EndpointName) -> String {
    format!("{}-{}-{}", name.protocol, this_user(), name.scope)
}

#[derive(Debug)]
pub struct Listener(UnixListener);

impl Listener {
    pub fn accept(&self) -> io::Result<Connection> {
        let (stream, _) = self.0.accept()?;
        Ok(Connection(unix::Connection::new(stream)))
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

fn peer_user(stream: &UnixStream) -> io::Result<u32> {
    Ok(rustix::net::sockopt::socket_peercred(stream)?.uid.as_raw())
}

pub fn bind(name: &EndpointName) -> io::Result<Bind> {
    let address = SocketAddr::from_abstract_name(abstract_name(name))?;
    match UnixListener::bind_addr(&address) {
        Ok(listener) => Ok(Bind::Bound(super::Listener(Listener(listener)))),
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => Ok(Bind::AlreadyRunning),
        Err(err) => Err(err),
    }
}

/// When the server's queue is full, Linux makes `connect` wait in the kernel
/// without a limit of its own. The socket is therefore created here, with a
/// send timeout, which also limits `connect`.
pub fn connect(name: &EndpointName, deadline: Instant) -> Result<Connection, ConnectError> {
    use rustix::io::Errno;
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, sockopt};

    let left = time_left(deadline).ok_or(ConnectError::TimedOut)?;
    let address = SocketAddrUnix::new_abstract_name(abstract_name(name).as_bytes())
        .map_err(|err| ConnectError::Io(err.into()))?;
    let fd = rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    )
    .map_err(|err| ConnectError::Io(err.into()))?;
    sockopt::set_socket_timeout(&fd, sockopt::Timeout::Send, Some(left)).map_err(|err| ConnectError::Io(err.into()))?;
    match rustix::net::connect(&fd, &address) {
        Ok(()) => Ok(Connection(unix::Connection::new(UnixStream::from(fd)))),
        Err(Errno::CONNREFUSED | Errno::NOENT) => Err(ConnectError::NoServer),
        Err(Errno::AGAIN | Errno::INPROGRESS | Errno::TIMEDOUT) => Err(ConnectError::TimedOut),
        Err(err) => Err(ConnectError::Io(err.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_number_is_not_part_of_the_display() {
        assert_eq!(x11_display(b":0"), b":0");
        assert_eq!(x11_display(b":0.1"), b":0");
        assert_eq!(x11_display(b"localhost:10.0"), b"localhost:10");
        assert_eq!(x11_display(b"[::1]:10.0"), b"[::1]:10");
    }

    #[test]
    fn the_groups_are_sorted_and_include_the_effective_group() {
        let groups = groups();
        assert!(groups.windows(2).all(|pair| pair[0] < pair[1]));
        // The second of the real, effective, saved and file system group IDs.
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let egid: u32 = status
            .lines()
            .find_map(|line| line.strip_prefix("Gid:"))
            .and_then(|ids| ids.split_whitespace().nth(1))
            .unwrap()
            .parse()
            .unwrap();
        assert!(groups.contains(&egid));
    }
}
