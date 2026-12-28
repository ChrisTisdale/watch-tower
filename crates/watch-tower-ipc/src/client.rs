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
//! The client's side: find the server, starting one if there is none, send
//! the files and read the response.
//!
//! Two rules cover every failure: only `OPENED` counts as success, and a
//! status the client doesn't know counts as "not opened". After anything else
//! the client opens the files in a window of its own, so a file may open twice
//! but is never dropped.

use crate::messages::open_response::Status;
use crate::messages::{ClientMessage, OpenRequest, ServerMessage, client_message, server_message};
use crate::scope::{self, Scope};
use crate::{MAX_PATHS, MESSAGE_LIMIT, limits, to_wire};
use prost::Message as _;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::thread;
use std::time::Instant;
use tracing::{debug, info, trace};
use watch_tower_platform::ipc::{self, ConnectError, Connection, ReceiveError};

/// What a client asks the server to open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenFiles {
    /// The files, absolute, in the order given. None asks for a new window.
    pub paths: Vec<PathBuf>,
    /// Whether the files go to a new window instead of the current one.
    pub new_window: bool,
    /// Whether to wait until the files' tabs are closed.
    pub wait_until_closed: bool,
    /// The token that lets the server bring its window to the front on
    /// Wayland: this process's `XDG_ACTIVATION_TOKEN`.
    pub activation_token: Option<String>,
    /// How many files the launch's folders have, if they are more than
    /// [`MAX_FOLDER_FILES`](crate::MAX_FOLDER_FILES). None of them is opened,
    /// and a window shows a notice.
    pub too_many_files: Option<usize>,
}

/// The server opened the files.
#[derive(Debug)]
pub enum Opened {
    /// The files are open, and the client can end.
    Done,
    /// The files are open, and [`FilesWait::wait`] returns when their tabs
    /// close.
    Waiting(FilesWait),
}

/// The connection of a client that waits for its files to close.
#[derive(Debug)]
pub struct FilesWait {
    connection: Connection,
}

/// Watch Tower ended before the files were closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerEnded;

impl fmt::Display for ServerEnded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Watch Tower ended before the files were closed")
    }
}

impl std::error::Error for ServerEnded {}

impl FilesWait {
    /// Waits, without a limit, until the server reports that the files' tabs
    /// have closed. Closing their window or quitting Watch Tower counts too.
    ///
    /// # Errors
    /// Returns [`ServerEnded`] if the connection ends without that report: the
    /// server crashed or was killed.
    pub fn wait(self) -> Result<(), ServerEnded> {
        let bytes = self
            .connection
            .receive(MESSAGE_LIMIT, None)
            .map_err(|_| ServerEnded)?;

        match ServerMessage::decode(bytes.as_slice()).map(|message| message.message) {
            Ok(Some(server_message::Message::FilesClosed(_))) => Ok(()),
            _ => Err(ServerEnded),
        }
    }
}

/// Why the client must open the files in a window of its own.
#[derive(Debug)]
pub enum OpenHere {
    /// A path couldn't be made absolute, or there are too many, or the request
    /// would be too large.
    CantSend(String),
    /// No server listened within the time allowed.
    NoServer,
    /// No server could be started; the client may try to become one itself.
    CantStartServer(io::Error),
    /// The endpoint belongs to another user.
    OtherUsersServer,
    /// The server didn't open the files, for the reason given.
    NotOpened(String),
    /// The connection was lost after the request was sent, or no response came
    /// in time: the files may be open twice.
    LostTouch(String),
    /// Anything else.
    Io(io::Error),
}

impl OpenHere {
    /// The warning to print.
    #[must_use]
    pub fn warning(&self) -> String {
        match self {
            Self::CantSend(why) => format!("Opening the files in a new window: {why}"),
            Self::NoServer => "Watch Tower didn't start in time; opening a new window".to_owned(),
            Self::CantStartServer(err) => format!("Couldn't start Watch Tower in the background: {err}"),
            Self::OtherUsersServer => {
                "Another user's process holds Watch Tower's endpoint; opening a new window".to_owned()
            }
            Self::NotOpened(detail) => {
                format!("The running Watch Tower didn't open the files ({detail}); opening a new window")
            }
            Self::LostTouch(why) => format!(
                "Lost touch with the running Watch Tower ({why}); opening the files in a new window, where they may \
                 be open twice"
            ),
            Self::Io(err) => format!("Couldn't reach the running Watch Tower: {err}"),
        }
    }
}

/// What one attempt at a server found.
enum Attempt {
    Opened(Opened),
    /// Nothing was opened, and the server may be gone soon; try again within
    /// the same time.
    Retry,
    OpenHere(OpenHere),
}

/// Hands `files` to the server of `scope`'s endpoint.
///
/// If nobody listens, `start_server` is called to start one, again after a
/// second if there is still nobody, and the client goes on connecting for up
/// to 5 seconds. A server that is shutting down refuses the request, and the
/// client waits within the same time for the next one.
///
/// # Errors
/// Returns why the client must open the files itself.
pub fn open_in_server(
    scope: &Scope,
    files: &OpenFiles,
    start_server: &mut dyn FnMut() -> io::Result<()>,
) -> Result<Opened, OpenHere> {
    let request = request(files)?;
    let endpoint = scope::endpoint(scope);
    let started = Instant::now();
    let deadline = started + limits::FIND_SERVER;
    debug!(
        endpoint = %endpoint.scope,
        files = files.paths.len(),
        new_window = files.new_window,
        wait = files.wait_until_closed,
        "Looking for the running Watch Tower"
    );

    let mut last_start: Option<Instant> = None;
    while Instant::now() < deadline {
        let connection = match ipc::connect(&endpoint, deadline) {
            Ok(connection) => connection,
            Err(ConnectError::NoServer) => {
                if last_start.is_none_or(|at| at.elapsed() >= limits::START_ANOTHER) {
                    debug!(
                        started = last_start.is_some(),
                        "Nobody is listening; starting a server"
                    );

                    start_server().map_err(OpenHere::CantStartServer)?;
                    last_start = Some(Instant::now());
                } else {
                    trace!("Nobody is listening yet");
                }

                thread::sleep(limits::RETRY);
                continue;
            }
            Err(ConnectError::TimedOut) => {
                trace!("Connecting timed out; trying again");
                thread::sleep(limits::RETRY);
                continue;
            }
            Err(ConnectError::Io(err)) => return Err(OpenHere::Io(err)),
        };

        trace!("Connected to the server");
        match attempt(connection, &request, files.wait_until_closed) {
            Attempt::Opened(opened) => {
                info!(
                    files = files.paths.len(),
                    waiting = matches!(opened, Opened::Waiting(_)),
                    elapsed = ?started.elapsed(),
                    "The running Watch Tower opened the files"
                );

                return Ok(opened);
            }
            Attempt::OpenHere(open_here) => return Err(open_here),
            Attempt::Retry => thread::sleep(limits::RETRY),
        }
    }

    Err(OpenHere::NoServer)
}

/// The encoded request, checked against the limits.
fn request(files: &OpenFiles) -> Result<Vec<u8>, OpenHere> {
    if files.paths.len() > MAX_PATHS {
        return Err(OpenHere::CantSend(format!("more than {MAX_PATHS} files")));
    }

    if let Some(path) = files.paths.iter().find(|path| !path.is_absolute()) {
        return Err(OpenHere::CantSend(format!(
            "{} isn't an absolute path",
            path.display()
        )));
    }

    let message = ClientMessage {
        message: Some(client_message::Message::OpenRequest(OpenRequest {
            paths: files.paths.iter().map(|path| to_wire(path)).collect(),
            new_window: files.new_window,
            wait_until_closed: files.wait_until_closed,
            activation_token: files.activation_token.clone().unwrap_or_default(),
            too_many_files: files
                .too_many_files
                .map_or(0, |count| u64::try_from(count).unwrap_or(u64::MAX)),
        })),
    };

    let bytes = message.encode_to_vec();
    if bytes.len() > MESSAGE_LIMIT {
        return Err(OpenHere::CantSend("the request is too large".to_owned()));
    }

    Ok(bytes)
}

fn receive(connection: &Connection, deadline: Instant) -> Result<ServerMessage, ReceiveError> {
    let bytes = connection.receive(MESSAGE_LIMIT, Some(deadline))?;
    ServerMessage::decode(bytes.as_slice()).map_err(|err| ReceiveError::Io(io::Error::other(err)))
}

fn attempt(connection: Connection, request: &[u8], wait_until_closed: bool) -> Attempt {
    match connection.peer_is_this_user() {
        Ok(true) => {}
        Ok(false) => return Attempt::OpenHere(OpenHere::OtherUsersServer),
        Err(err) => return Attempt::OpenHere(OpenHere::Io(err)),
    }

    #[cfg(windows)]
    connection.allow_foreground();
    if connection
        .send(request, Instant::now() + limits::SEND)
        .is_err()
    {
        // A message that wasn't sent whole is thrown away by the server.
        debug!("Couldn't send the request whole; trying again");
        return Attempt::Retry;
    }

    // The server answers itself when it can't take the request, so this only
    // runs out if it is suspended. It is the longest the server may take,
    // which is while its first window opens.
    let deadline = Instant::now() + limits::RESPONSE_WHILE_LOADING;
    let response = match receive(&connection, deadline) {
        Ok(ServerMessage {
            message: Some(server_message::Message::OpenResponse(response)),
        }) => response,
        Ok(_) => return Attempt::OpenHere(OpenHere::LostTouch("an unexpected answer".to_owned())),
        Err(ReceiveError::TimedOut) => return Attempt::OpenHere(OpenHere::LostTouch("no answer in time".to_owned())),
        Err(err) => return Attempt::OpenHere(OpenHere::LostTouch(err.to_string())),
    };

    match Status::try_from(response.status) {
        Ok(Status::Opened) if wait_until_closed => Attempt::Opened(Opened::Waiting(FilesWait { connection })),
        Ok(Status::Opened) => Attempt::Opened(Opened::Done),
        Ok(Status::ShuttingDown) => {
            debug!("The server is shutting down; looking for the next one");
            Attempt::Retry
        }
        Ok(Status::NotOpened | Status::Unspecified) | Err(_) => Attempt::OpenHere(OpenHere::NotOpened(response.detail)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::OpenResponse;
    use crate::server::{self, Start};
    use std::sync::atomic::{AtomicU32, Ordering};
    use watch_tower_platform::test_support::{TIME_LIMIT, in_time};

    fn test_scope() -> Scope {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = format!(
            "/watch-tower-test/client/{}/{}",
            ipc::test_process_number().expect("process number"),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );

        scope::current(std::path::Path::new(&dir))
    }

    fn files(wait_until_closed: bool) -> OpenFiles {
        OpenFiles {
            paths: vec![std::path::absolute("a.log").expect("absolute")],
            new_window: false,
            wait_until_closed,
            activation_token: None,
            too_many_files: None,
        }
    }

    fn no_server() -> io::Result<()> {
        Err(io::Error::other("no server in tests"))
    }

    fn bind(scope: &Scope) -> (server::Server, server::Requests) {
        let server::Bind::Bound(endpoint) = server::bind(scope).expect("bind") else {
            panic!("already running");
        };

        let (server, requests) = endpoint.start().expect("start");
        server.mark_ready();
        (server, requests)
    }

    /// A stand-in for the UI: starts every request and answers it with
    /// `answer`.
    fn serve(scope: &Scope, answer: impl Fn(server::ActiveRequest) + Send + 'static) -> server::Server {
        let (server, requests) = bind(scope);
        thread::spawn(move || {
            while let Ok(request) = requests.recv_blocking() {
                if let Start::Started(active) = request.start() {
                    answer(active);
                }
            }
        });

        server
    }

    #[test]
    fn the_server_opens_the_files() {
        let scope = test_scope();
        let _server = serve(&scope, |active| {
            assert_eq!(active.paths, files(false).paths);
            drop(active.opened());
        });

        assert!(matches!(
            open_in_server(&scope, &files(false), &mut no_server),
            Ok(Opened::Done)
        ));
    }

    #[test]
    fn a_client_waits_until_its_files_close() {
        let scope = test_scope();
        let (guards, kept) = std::sync::mpsc::channel();
        let _server = serve(&scope, move |active| {
            guards.send(active.opened()).expect("send");
        });

        let Ok(Opened::Waiting(waiting)) = open_in_server(&scope, &files(true), &mut no_server) else {
            panic!("not waiting");
        };

        let guard = kept.recv_timeout(TIME_LIMIT).expect("guard");
        let waiter = thread::spawn(move || waiting.wait());
        thread::sleep(std::time::Duration::from_millis(50));
        assert!(!waiter.is_finished(), "the tab is still open");
        drop(guard);
        assert_eq!(in_time(move || waiter.join().expect("waiter")), Ok(Ok(())));
    }

    #[test]
    fn quitting_ends_the_wait_too() {
        let scope = test_scope();
        let (guards, kept) = std::sync::mpsc::channel();
        let server = serve(&scope, move |active| {
            guards.send(active.opened()).expect("send");
        });

        let Ok(Opened::Waiting(waiting)) = open_in_server(&scope, &files(true), &mut no_server) else {
            panic!("not waiting");
        };

        let _guard = kept.recv_timeout(TIME_LIMIT).expect("guard");
        server.shut_down();
        assert_eq!(in_time(move || waiting.wait()), Ok(Ok(())));
    }

    #[test]
    fn a_failed_window_means_opening_the_files_here() {
        let scope = test_scope();
        let _server = serve(&scope, |active| active.window_failed("no window"));
        let result = open_in_server(&scope, &files(false), &mut no_server);
        assert!(
            matches!(&result, Err(OpenHere::NotOpened(detail)) if detail == "no window"),
            "{result:?}"
        );
    }

    #[test]
    fn a_client_with_no_server_starts_one() {
        let scope = test_scope();
        let mut server = None;
        let starting = scope.clone();
        let mut start = || {
            server = Some(serve(&starting, |active| drop(active.opened())));
            Ok(())
        };

        assert!(matches!(
            open_in_server(&scope, &files(false), &mut start),
            Ok(Opened::Done)
        ));
        assert!(server.is_some());
    }

    #[test]
    fn a_server_shutting_down_is_passed_over_for_the_next() {
        let scope = test_scope();
        let ipc::Bind::Bound(mut ending) = ipc::bind(&scope::endpoint(&scope)).expect("bind") else {
            panic!("already running");
        };

        let mut first = Some(thread::spawn(move || {
            let deadline = Instant::now() + limits::SERVER_RECEIVE;
            let connection = ending.accept().expect("accept");
            connection
                .receive(MESSAGE_LIMIT, Some(deadline))
                .expect("a request");

            drop(ending);
            let refusal = ServerMessage {
                message: Some(server_message::Message::OpenResponse(OpenResponse {
                    status: Status::ShuttingDown.into(),
                    detail: String::new(),
                })),
            };

            connection
                .send(&refusal.encode_to_vec(), deadline)
                .expect("refuse");

            assert!(matches!(
                connection.receive(MESSAGE_LIMIT, Some(deadline)),
                Err(ReceiveError::Closed)
            ));
        }));

        let mut next = None;
        let mut start = || {
            if let Some(first) = first.take() {
                in_time(move || first.join().expect("the first server")).expect("ends in time");
            }

            next = Some(serve(&scope, |active| drop(active.opened())));
            Ok(())
        };

        assert!(matches!(
            open_in_server(&scope, &files(false), &mut start),
            Ok(Opened::Done)
        ));
        assert!(next.is_some(), "the next server opened them");
    }

    #[test]
    fn relative_paths_and_too_many_files_arent_sent() {
        let mut relative = files(false);
        relative.paths = vec![PathBuf::from("a.log")];
        assert!(matches!(request(&relative), Err(OpenHere::CantSend(_))));
        let mut many = files(false);
        many.paths = vec![many.paths[0].clone(); MAX_PATHS + 1];
        assert!(matches!(request(&many), Err(OpenHere::CantSend(_))));
    }
}
