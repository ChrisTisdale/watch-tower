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

//! Systems without an endpoint, such as FreeBSD. Every launch opens a window
//! of its own there.

use super::{Bind, ConnectError, EndpointName, ReceiveError, ScopeFacts};
use std::io;
use std::time::Instant;

fn unsupported() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "no endpoint on this system")
}

pub fn scope_facts() -> ScopeFacts {
    ScopeFacts::default()
}

pub fn has_display() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
        || std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
}

pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

pub fn bind(_: &EndpointName) -> io::Result<Bind> {
    Err(unsupported())
}

pub fn connect(_: &EndpointName, _: Instant) -> Result<Connection, ConnectError> {
    Err(ConnectError::Io(unsupported()))
}

#[derive(Debug)]
pub enum Listener {}

#[derive(Debug)]
pub enum Connection {}

impl Listener {
    pub fn accept(&self) -> io::Result<Connection> {
        match *self {}
    }
}

impl Connection {
    pub fn send(&self, _: &[u8], _: Instant) -> io::Result<()> {
        match *self {}
    }

    pub fn receive(&self, _: usize, _: Option<Instant>) -> Result<Vec<u8>, ReceiveError> {
        match *self {}
    }

    pub fn peer_is_this_user(&self) -> io::Result<bool> {
        match *self {}
    }
}
