/*
 * watch-tower
 * Copyright (C) 2026-2027 Chris Tisdale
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

//! How a launch hands its files to the Watch Tower that is already running.
//!
//! One process, the *server*, has all the windows. It binds an endpoint, which
//! only one process of a [scope] can do. A later launch is a *client*: it
//! connects, sends the files and exits, or opens them in a window of its own if
//! anything goes wrong. A file may open twice; it is never dropped.
//!
//! - [`messages`]: the protocol, as protobuf messages.
//! - [`scope`]: who may share a process, and the endpoint's name.
//! - [`client`]: the client's side of the exchange.
//! - [`server`]: the server's side, which hands requests to the UI.
//!
//! The transport, which delivers whole messages, is
//! [`watch_tower_platform::ipc`]. This crate has no unsafe code and no GPUI.

pub mod client;
pub mod messages;
pub mod scope;
pub mod server;
mod wire_path;

pub use wire_path::{from_text, from_wire, to_text, to_wire};

use std::time::Duration;

/// The protocol's name and major version, part of the endpoint's name. Peers
/// with different major versions never meet.
pub const PROTOCOL: &str = "watch-tower-v1";

/// The largest message in either direction.
pub const MESSAGE_LIMIT: usize = 1024 * 1024;

/// The most paths one request holds. A larger launch opens a window of its own.
pub const MAX_PATHS: usize = 500;

/// The most files that the folders of one launch open. Each open file has a
/// tab and a file watcher of its own.
pub const MAX_FOLDER_FILES: usize = 100;

/// The time limits of the exchange, in one place.
pub mod limits {
    use super::Duration;

    /// How long a client looks for a server that isn't shutting down.
    pub const FIND_SERVER: Duration = Duration::from_secs(5);
    /// How often a client tries again to connect.
    pub const RETRY: Duration = Duration::from_millis(20);
    /// After how long without a server a client starts another, since an
    /// earlier one may have been ending.
    pub const START_ANOTHER: Duration = Duration::from_secs(1);
    /// How long either side may take to send one message.
    pub const SEND: Duration = Duration::from_secs(2);
    /// How long the server waits for the client's request, and for the client
    /// to close the connection.
    pub const SERVER_RECEIVE: Duration = Duration::from_secs(2);
    /// How long the UI may take to start a request.
    pub const START: Duration = Duration::from_secs(2);
    /// How long the UI may take to start a request while the server is still
    /// loading.
    pub const START_WHILE_LOADING: Duration = Duration::from_secs(10);
    /// How long the UI may take to answer a started request.
    pub const ANSWER: Duration = Duration::from_secs(3);
    /// How long the server waits for the UI to start and answer a request
    /// before it gives up without a response: a second longer than the UI may
    /// take, so that an answer given just in time still goes out.
    pub const RESPONSE: Duration = Duration::from_secs(6);
    /// The same while the server is still loading. A client waits this long
    /// for `OpenResponse` in any case, as it can't tell whether the server is
    /// loading.
    pub const RESPONSE_WHILE_LOADING: Duration = Duration::from_secs(14);
    /// How long a server with no window and no request stays.
    pub const IDLE: Duration = Duration::from_secs(10);
    /// How long a server that quits gives its connections to send their last
    /// messages. GPUI waits at most 200 ms for it.
    pub const DRAIN: Duration = Duration::from_millis(150);
}

/// The most connections a server serves at a time, without those waiting for
/// files to close. Past the limit it stops accepting, and clients wait.
pub const MAX_CONNECTIONS: usize = 256;
