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
//! The server's side: the running Watch Tower binds the endpoint, accepts
//! connections and hands each request to the UI.
//!
//! One thread accepts connections, and each connection gets a thread of its
//! own until it ends. A connection thread reads the request, refuses it
//! itself if the server is shutting down or busy, and otherwise sends it on a
//! channel, which the UI receives from on its main thread. The UI
//! [starts](PendingRequest::start) a request in one turn of the main thread,
//! opens its files and [answers](ActiveRequest::opened) it.
//!
//! A request moves once, from *pending* to either *started* or *cancelled*.
//! If the UI doesn't start it in time, the connection thread cancels it and
//! answers `NOT_OPENED`, and a cancelled request is never started later. The
//! server is then *busy*: later requests are refused at once until the UI
//! comes across the cancelled one. *Busy* isn't a flag of its own but the set
//! of overdue requests, which changes under the same lock as each request's
//! state, so that the server can't stay busy for good.

use crate::client::OpenFiles;
use crate::messages::open_response::Status;
use crate::messages::{
    ClientMessage, FilesClosed, OpenRequest, OpenResponse, ServerMessage, client_message, server_message,
};
use crate::scope::{self, Scope};
use crate::{MAX_CONNECTIONS, MAX_PATHS, MESSAGE_LIMIT, from_wire, limits};
use prost::Message as _;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tracing::{debug, info, info_span, trace, warn};
use watch_tower_platform::error_field;
#[cfg(target_os = "macos")]
use watch_tower_platform::ipc::Closer;
use watch_tower_platform::ipc::{self, Connection, Listener, ReceiveError};

const SHUTTING_DOWN: &str = "the application is quitting";

/// What [`bind`] found.
#[derive(Debug)]
pub enum Bind {
    /// This process has the endpoint; [`Endpoint::start`] starts serving it.
    Bound(Box<Endpoint>),
    /// Another process has it: a server is already running.
    AlreadyRunning,
}

/// Creates the endpoint of `scope`, which only one process can do at a time.
/// This needs no configuration and no GPUI, so a process does it first of all.
///
/// # Errors
/// Returns the error if no process can have the endpoint, so that this one
/// must open a window of its own.
pub fn bind(scope: &Scope) -> io::Result<Bind> {
    let name = scope::endpoint(scope);
    Ok(match ipc::bind(&name)? {
        ipc::Bind::Bound(listener) => {
            info!(endpoint = %name.scope, "Bound the endpoint; this process is the server");
            Bind::Bound(Box::new(Endpoint { listener }))
        }
        ipc::Bind::AlreadyRunning => {
            debug!(endpoint = %name.scope, "Another process has the endpoint");
            Bind::AlreadyRunning
        }
    })
}

/// The endpoint this process has, before it serves it.
#[derive(Debug)]
pub struct Endpoint {
    listener: Listener,
}

impl Endpoint {
    /// Starts accepting connections. Requests wait on the channel until the
    /// UI receives them. Until [`Server::mark_ready`] the server is loading,
    /// and the UI has longer to start them.
    ///
    /// # Errors
    /// Returns the error if the accepting thread can't be started.
    pub fn start(self) -> io::Result<(Server, Requests)> {
        let (sender, receiver) = async_channel::unbounded();
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            requests: sender,
            #[cfg(target_os = "macos")]
            closer: self.listener.closer(),
        });

        let accepting = Arc::clone(&shared);
        let Self { mut listener } = self;
        thread::Builder::new()
            .name("ipc-accept".to_owned())
            .spawn(move || accept(&accepting, &mut listener))?;

        Ok((Server { shared }, receiver))
    }
}

/// The requests for the UI, in the order they arrived.
pub type Requests = async_channel::Receiver<PendingRequest>;

/// The UI's handle on the server.
#[derive(Debug, Clone)]
pub struct Server {
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    requests: async_channel::Sender<PendingRequest>,
    /// Removes the socket file macOS leaves; other systems leave none.
    #[cfg(target_os = "macos")]
    closer: Closer,
}

#[derive(Debug, Default)]
struct State {
    next_ticket: u64,
    tickets: HashMap<u64, Ticket>,
    /// The requests that were cancelled or ran out of time and that the UI
    /// hasn't come across since. The server is busy while there are any.
    busy: HashSet<u64>,
    shutting_down: bool,
    ready: bool,
    /// Connections, without those waiting for files to close.
    serving: usize,
    connections: usize,
}

#[derive(Debug)]
struct Ticket {
    phase: Phase,
    /// The connection gave up waiting; whoever answers the request removes it.
    abandoned: bool,
    /// The tabs of a request that waits for them have closed. Kept apart
    /// from the phase, as they can close before the connection reads the
    /// answer.
    files_closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Pending,
    Cancelled,
    Started,
    Answered(Status, String),
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, timeout: Option<Duration>) -> MutexGuard<'a, State> {
        match timeout {
            Some(timeout) => {
                self.changed
                    .wait_timeout(state, timeout)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner),
        }
    }

    fn change(&self, update: impl FnOnce(&mut State)) {
        update(&mut self.lock());
        self.changed.notify_all();
    }
}

impl State {
    /// Why a request that arrives now is refused before it is queued, if it
    /// is: the server quits, or its main thread stopped reacting recently.
    fn refusal(&self) -> Option<(Status, &'static str)> {
        if self.shutting_down {
            Some((Status::ShuttingDown, SHUTTING_DOWN))
        } else if !self.busy.is_empty() {
            Some((Status::NotOpened, "the window is busy"))
        } else {
            None
        }
    }
}

impl Server {
    /// Queues files of this process's own, such as those it was started with,
    /// in the same way as a client's. Nobody waits for the answer.
    pub fn open_own_files(&self, files: OpenFiles) {
        let request = PendingRequest {
            paths: files.paths,
            new_window: files.new_window,
            wait_until_closed: false,
            activation_token: None,
            too_many_files: files.too_many_files,
            shared: Arc::clone(&self.shared),
            ticket: None,
        };

        if self.shared.requests.try_send(request).is_err() {
            warn!("The UI no longer takes requests");
        }
    }

    /// Notes that the UI runs and receives requests.
    pub fn mark_ready(&self) {
        self.shared.change(|state| state.ready = true);
    }

    /// Marks the server as shutting down: from now on no request is started
    /// and none is answered with `OPENED`, and the clients that wait for files
    /// are told they closed. Call this in the same turn of the main thread as
    /// quitting.
    pub fn shut_down(&self) {
        let newly = !self.is_shutting_down();
        self.shared.change(|state| state.shutting_down = true);
        if newly {
            info!("No longer taking requests, as the application quits");
        }
    }

    /// Whether [`Self::shut_down`] was called.
    #[must_use]
    pub fn is_shutting_down(&self) -> bool {
        self.shared.lock().shutting_down
    }

    /// Whether a request is waiting for the UI to start it.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        self.shared
            .lock()
            .tickets
            .values()
            .any(|ticket| ticket.phase == Phase::Pending)
    }

    /// Gives the connections up to `timeout` to send their last messages,
    /// then removes what the endpoint leaves on disk. For the end of the
    /// process; it doesn't need the main thread.
    pub fn drain(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        while state.connections > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                debug!(
                    connections = state.connections,
                    "Connections still open as the application quits"
                );

                break;
            }

            state = self.shared.wait(state, Some(left));
        }

        drop(state);
        #[cfg(target_os = "macos")]
        self.shared.closer.close();
    }
}

/// Files that a client asked to open, not yet started by the UI.
pub struct PendingRequest {
    /// The files, absolute, in the order given. None asks for a new window.
    pub paths: Vec<PathBuf>,
    /// Whether the files go to a new window instead of the current one.
    pub new_window: bool,
    /// Whether the client waits until the files' tabs are closed.
    pub wait_until_closed: bool,
    /// The client's token for bringing the window to the front on Wayland.
    pub activation_token: Option<String>,
    /// How many files the launch's folders have, if they are more than
    /// [`MAX_FOLDER_FILES`](crate::MAX_FOLDER_FILES). None of them is opened,
    /// and a window shows a notice.
    pub too_many_files: Option<usize>,
    shared: Arc<Shared>,
    ticket: Option<u64>,
}

impl fmt::Debug for PendingRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingRequest")
            .field("paths", &self.paths.len())
            .field("new_window", &self.new_window)
            .field("wait_until_closed", &self.wait_until_closed)
            .field("activation_token", &self.activation_token.is_some())
            .field("too_many_files", &self.too_many_files)
            .field("ticket", &self.ticket)
            .finish_non_exhaustive()
    }
}

/// What [`PendingRequest::start`] found.
#[derive(Debug)]
pub enum Start {
    /// The request is the UI's now, and must be answered.
    Started(ActiveRequest),
    /// The connection gave up waiting; the request must not be carried out.
    Cancelled,
    /// The server is shutting down; the client has been told.
    ShuttingDown,
}

impl PendingRequest {
    /// Takes the request on. Call this in the same turn of the main thread as
    /// choosing the window, and open its files in that turn if the window
    /// exists.
    #[must_use]
    pub fn start(mut self) -> Start {
        let ticket = self.ticket.take();
        let paths = std::mem::take(&mut self.paths);
        let activation_token = self.activation_token.take();
        let new_window = self.new_window;
        let wait_until_closed = self.wait_until_closed;
        let too_many_files = self.too_many_files;
        let shared = Arc::clone(&self.shared);
        drop(self);
        let mut state = shared.lock();
        let shutting_down = state.shutting_down;
        if let Some(id) = ticket {
            let Some(entry) = state.tickets.get_mut(&id) else {
                return Start::Cancelled;
            };

            match entry.phase {
                Phase::Pending if shutting_down => {
                    entry.phase = Phase::Answered(Status::ShuttingDown, SHUTTING_DOWN.to_owned());
                    drop(state);
                    shared.changed.notify_all();
                    return Start::ShuttingDown;
                }
                Phase::Pending => entry.phase = Phase::Started,
                _ => {
                    state.tickets.remove(&id);
                    state.busy.remove(&id);
                    drop(state);
                    shared.changed.notify_all();
                    debug!(ticket = id, "Skipped a cancelled request");
                    return Start::Cancelled;
                }
            }
        } else if shutting_down {
            return Start::ShuttingDown;
        }

        drop(state);
        shared.changed.notify_all();
        Start::Started(ActiveRequest {
            paths,
            new_window,
            wait_until_closed,
            activation_token,
            too_many_files,
            shared,
            ticket,
            answered: false,
        })
    }
}

impl Drop for PendingRequest {
    fn drop(&mut self) {
        let Some(id) = self.ticket else {
            return;
        };

        self.shared.change(|state| {
            state.busy.remove(&id);
            match state.tickets.get_mut(&id) {
                Some(ticket) if ticket.phase == Phase::Pending => {
                    ticket.phase = Phase::Answered(Status::ShuttingDown, SHUTTING_DOWN.to_owned());
                }
                Some(_) => drop(state.tickets.remove(&id)),
                None => {}
            }
        });
    }
}

/// A request the UI has started. If it is dropped unanswered, the client is
/// told that the window couldn't be opened.
pub struct ActiveRequest {
    /// The files, absolute, in the order given. None asks for a new window.
    pub paths: Vec<PathBuf>,
    /// Whether the files go to a new window instead of the current one.
    pub new_window: bool,
    /// Whether the client waits until the files' tabs are closed.
    pub wait_until_closed: bool,
    /// The client's token for bringing the window to the front on Wayland.
    pub activation_token: Option<String>,
    /// How many files the launch's folders have, if they are more than
    /// [`MAX_FOLDER_FILES`](crate::MAX_FOLDER_FILES). None of them is opened,
    /// and a window shows a notice.
    pub too_many_files: Option<usize>,
    shared: Arc<Shared>,
    ticket: Option<u64>,
    answered: bool,
}

impl fmt::Debug for ActiveRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveRequest")
            .field("paths", &self.paths.len())
            .field("new_window", &self.new_window)
            .field("wait_until_closed", &self.wait_until_closed)
            .field("activation_token", &self.activation_token.is_some())
            .field("too_many_files", &self.too_many_files)
            .field("ticket", &self.ticket)
            .finish_non_exhaustive()
    }
}

impl ActiveRequest {
    /// Every file has a tab. Answers `OPENED`, unless the server began
    /// shutting down in the meantime, and returns what the window must keep
    /// until the tabs it opened or selected for the request are closed.
    #[must_use]
    pub fn opened(mut self) -> WaitGuard {
        let shutting_down = self.shared.lock().shutting_down;
        if shutting_down {
            self.answer(Status::ShuttingDown, SHUTTING_DOWN);
            return WaitGuard { shared: None };
        }

        self.answer(Status::Opened, "");
        WaitGuard {
            shared: self
                .wait_until_closed
                .then(|| self.ticket.map(|id| (Arc::clone(&self.shared), id)))
                .flatten(),
        }
    }

    /// The window couldn't be opened.
    pub fn window_failed(mut self, detail: &str) {
        self.answer(Status::NotOpened, detail);
    }

    /// The server began shutting down before the files were opened.
    pub fn shutting_down(mut self) {
        self.answer(Status::ShuttingDown, SHUTTING_DOWN);
    }

    fn answer(&mut self, status: Status, detail: &str) {
        self.answered = true;
        let Some(id) = self.ticket else {
            return;
        };

        self.shared.change(|state| {
            state.busy.remove(&id);
            if let Some(ticket) = state.tickets.get_mut(&id) {
                ticket.phase = Phase::Answered(status, detail.to_owned());
                if ticket.abandoned {
                    state.tickets.remove(&id);
                }
            }
        });
    }
}

impl Drop for ActiveRequest {
    fn drop(&mut self) {
        if !self.answered {
            self.answer(Status::NotOpened, "the request was dropped");
        }
    }
}

/// Kept by the window that has the tabs of a request whose client waits for
/// them. Dropping it, once those tabs or their window are closed, tells the
/// client.
pub struct WaitGuard {
    shared: Option<(Arc<Shared>, u64)>,
}

impl WaitGuard {
    /// Whether a client waits for these tabs.
    #[must_use]
    pub const fn is_waited_on(&self) -> bool {
        self.shared.is_some()
    }
}

impl fmt::Debug for WaitGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitGuard")
            .field("ticket", &self.shared.as_ref().map(|(_, id)| id))
            .finish()
    }
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        if let Some((shared, id)) = self.shared.take() {
            shared.change(|state| {
                if let Some(ticket) = state.tickets.get_mut(&id) {
                    ticket.files_closed = true;
                }
            });
        }
    }
}

/// Decrements the connection counts when a connection thread ends.
struct ConnectionGuard {
    shared: Arc<Shared>,
    serving: bool,
}

impl ConnectionGuard {
    /// The connection now waits for files to close, and doesn't count towards
    /// [`MAX_CONNECTIONS`].
    fn leave_serving(&mut self) {
        if std::mem::take(&mut self.serving) {
            self.shared.change(|state| state.serving -= 1);
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let serving = self.serving;
        self.shared.change(|state| {
            state.connections -= 1;
            if serving {
                state.serving -= 1;
            }
        });
    }
}

fn accept(shared: &Arc<Shared>, listener: &mut Listener) {
    let mut accepted: u64 = 0;
    loop {
        let mut state = shared.lock();
        while state.serving >= MAX_CONNECTIONS {
            state = shared.wait(state, None);
        }

        drop(state);
        match listener.accept() {
            Ok(connection) => {
                accepted += 1;
                let number = accepted;
                trace!(connection = number, "Accepted a connection");
                shared.change(|state| {
                    state.serving += 1;
                    state.connections += 1;
                });

                let guard = ConnectionGuard {
                    shared: Arc::clone(shared),
                    serving: true,
                };

                let spawned = thread::Builder::new()
                    .name("ipc-connection".to_owned())
                    .spawn(move || {
                        let _span = info_span!("connection", number).entered();
                        let mut guard = guard;
                        let shared = Arc::clone(&guard.shared);
                        serve(&shared, connection, &mut guard);
                    });

                if let Err(err) = spawned {
                    warn!(
                        error = error_field(&err),
                        "Couldn't start a thread for a connection"
                    );
                }
            }
            Err(err) => {
                warn!(error = error_field(&err), "Couldn't accept a connection");
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn send(connection: &Connection, message: server_message::Message) -> io::Result<()> {
    let message = ServerMessage {
        message: Some(message),
    };

    connection.send(&message.encode_to_vec(), Instant::now() + limits::SEND)
}

fn receive(connection: &Connection) -> Result<Option<client_message::Message>, ReceiveError> {
    let bytes = connection.receive(MESSAGE_LIMIT, Some(Instant::now() + limits::SERVER_RECEIVE))?;
    let message = ClientMessage::decode(bytes.as_slice()).map_err(|err| ReceiveError::Io(io::Error::other(err)))?;
    Ok(message.message)
}

fn response(status: Status, detail: &str) -> server_message::Message {
    server_message::Message::OpenResponse(OpenResponse {
        status: status.into(),
        detail: detail.to_owned(),
    })
}

/// The client closes first, after reading the response. Its end is waited
/// for, for a while, so that the server never discards a message the client
/// hasn't read yet; then this end is closed.
fn finish_connection(connection: Connection) {
    match connection.receive(MESSAGE_LIMIT, Some(Instant::now() + limits::SERVER_RECEIVE)) {
        Err(ReceiveError::Closed) => {}
        Ok(message) => debug!(
            bytes = message.len(),
            "The client sent another message instead of closing the connection"
        ),
        Err(err) => debug!(error = %err, "The client didn't close the connection"),
    }

    drop(connection);
}

fn serve(shared: &Arc<Shared>, connection: Connection, guard: &mut ConnectionGuard) {
    match connection.peer_is_this_user() {
        Ok(true) => {}
        Ok(false) => {
            warn!("Refused a connection from another user");
            return;
        }
        Err(err) => {
            warn!(error = error_field(&err), "Couldn't check who connected");
            return;
        }
    }

    trace!("The client is this user");
    let request = match receive(&connection) {
        Ok(Some(client_message::Message::OpenRequest(request))) => request,
        Ok(None) => {
            let _ = send(
                &connection,
                response(Status::NotOpened, "a message this version doesn't know"),
            );

            finish_connection(connection);
            return;
        }
        Err(ReceiveError::Closed) => return,
        Err(err) => {
            debug!(error = error_field(&err), "No request from a client");
            return;
        }
    };

    let started = Instant::now();
    let files = request.paths.len();
    let new_window = request.new_window;
    let (status, detail, waiting) = match validate(&request) {
        Ok(valid) => {
            debug!(
                paths = ?valid.paths,
                new_window,
                wait = valid.wait_until_closed,
                "Received a request"
            );

            carry_out(shared, valid)
        }
        Err(detail) => (Some(Status::NotOpened), detail, None),
    };

    let Some(status) = status else {
        warn!(elapsed = ?started.elapsed(), "Gave up waiting for the UI to answer a request");
        return;
    };

    info!(%status, %detail, files, new_window, elapsed = ?started.elapsed(), "Answered a request");
    if send(&connection, response(status, &detail)).is_err() {
        if let Some(id) = waiting {
            shared.change(|state| drop(state.tickets.remove(&id)));
        }

        return;
    }

    if let Some(id) = waiting {
        guard.leave_serving();
        wait_until_closed(shared, id);
        if send(
            &connection,
            server_message::Message::FilesClosed(FilesClosed {}),
        )
        .is_err()
        {
            debug!("The client waiting for its files has gone");
            return;
        }
    }

    finish_connection(connection);
}

#[derive(Debug)]
struct Valid {
    paths: Vec<PathBuf>,
    new_window: bool,
    wait_until_closed: bool,
    activation_token: Option<String>,
    too_many_files: Option<usize>,
}

/// The longest activation token taken. Compositors hand out far shorter ones.
const MAX_ACTIVATION_TOKEN: usize = 1024;

/// The activation token of a request, if it has one that Wayland can carry.
/// One that can't only means the window isn't brought to the front, so it
/// doesn't refuse the request.
fn activation_token(token: &str) -> Option<String> {
    if token.is_empty() {
        return None;
    }

    if token.len() > MAX_ACTIVATION_TOKEN || token.contains('\0') {
        debug!("Ignored an activation token that Wayland can't carry");
        return None;
    }

    Some(token.to_owned())
}

/// The request with its paths decoded, or why it breaks a rule.
fn validate(request: &OpenRequest) -> Result<Valid, String> {
    if request.paths.len() > MAX_PATHS {
        return Err(format!("more than {MAX_PATHS} paths"));
    }

    let mut paths = Vec::with_capacity(request.paths.len());
    for path in &request.paths {
        let Some(path) = from_wire(path) else {
            return Err("a path that isn't whole code units".to_owned());
        };

        if !path.is_absolute() {
            return Err("a relative path".to_owned());
        }

        paths.push(path);
    }

    Ok(Valid {
        paths,
        new_window: request.new_window,
        wait_until_closed: request.wait_until_closed,
        activation_token: activation_token(&request.activation_token),
        too_many_files: (request.too_many_files > 0)
            .then(|| usize::try_from(request.too_many_files).unwrap_or(usize::MAX)),
    })
}

/// Hands the request to the UI and waits for it. Returns the status, its
/// detail and, for a request that waits for its files, its ticket. No status
/// means the UI didn't answer in time, and the client gets no response.
fn carry_out(shared: &Arc<Shared>, valid: Valid) -> (Option<Status>, String, Option<u64>) {
    let started = Instant::now();
    let mut state = shared.lock();
    if let Some((status, detail)) = state.refusal() {
        return (Some(status), detail.to_owned(), None);
    }

    let loading = !state.ready;
    state.next_ticket += 1;
    let id = state.next_ticket;
    state.tickets.insert(
        id,
        Ticket {
            phase: Phase::Pending,
            abandoned: false,
            files_closed: false,
        },
    );

    drop(state);
    let wait = valid.wait_until_closed;
    let request = PendingRequest {
        paths: valid.paths,
        new_window: valid.new_window,
        wait_until_closed: wait,
        activation_token: valid.activation_token,
        too_many_files: valid.too_many_files,
        shared: Arc::clone(shared),
        ticket: Some(id),
    };

    if shared.requests.try_send(request).is_err() {
        shared.change(|state| drop(state.tickets.remove(&id)));
        return (
            Some(Status::ShuttingDown),
            "the UI no longer takes requests".to_owned(),
            None,
        );
    }

    let start_by = started
        + if loading {
            limits::START_WHILE_LOADING
        } else {
            limits::START
        };

    let give_up = started
        + if loading {
            limits::RESPONSE_WHILE_LOADING
        } else {
            limits::RESPONSE
        };

    wait_for_answer(shared, id, wait, start_by, give_up)
}

/// Waits until the UI has answered the request of ticket `id`. Cancels it if
/// the UI hasn't started it by `start_by`, and gives up on a started one at
/// `give_up`. Returns the same as [`carry_out`].
fn wait_for_answer(
    shared: &Shared,
    id: u64,
    wait: bool,
    start_by: Instant,
    give_up: Instant,
) -> (Option<Status>, String, Option<u64>) {
    let mut answer_by = None;
    let mut state = shared.lock();
    loop {
        let now = Instant::now();
        let phase = state.tickets.get(&id).map(|ticket| ticket.phase.clone());
        let next = match phase {
            Some(Phase::Pending) if state.shutting_down => {
                state.tickets.remove(&id);
                return (Some(Status::ShuttingDown), SHUTTING_DOWN.to_owned(), None);
            }
            Some(Phase::Pending) if now >= start_by => {
                if let Some(ticket) = state.tickets.get_mut(&id) {
                    ticket.phase = Phase::Cancelled;
                }

                state.busy.insert(id);
                warn!("The UI didn't start a request in time; cancelled it");
                return (
                    Some(Status::NotOpened),
                    "the window didn't react in time".to_owned(),
                    None,
                );
            }
            Some(Phase::Pending) => start_by,
            Some(Phase::Started) => {
                let answer = *answer_by.get_or_insert(now + limits::ANSWER);
                if now >= answer && state.busy.insert(id) {
                    warn!("The UI hasn't answered a started request in time");
                }

                if now >= give_up {
                    if let Some(ticket) = state.tickets.get_mut(&id) {
                        ticket.abandoned = true;
                    }

                    return (None, String::new(), None);
                }

                if now >= answer { give_up } else { answer }
            }
            Some(Phase::Answered(status, detail)) => {
                let waiting = wait && status == Status::Opened;
                if !waiting {
                    state.tickets.remove(&id);
                }

                return (Some(status), detail, waiting.then_some(id));
            }
            Some(Phase::Cancelled) | None => {
                return (
                    Some(Status::NotOpened),
                    "the request was lost".to_owned(),
                    None,
                );
            }
        };

        state = shared.wait(state, Some(next.saturating_duration_since(now)));
    }
}

/// Waits until the request's tabs are closed, or the server shuts down.
fn wait_until_closed(shared: &Shared, id: u64) {
    let mut state = shared.lock();
    while !state.shutting_down
        && state
            .tickets
            .get(&id)
            .is_some_and(|ticket| !ticket.files_closed)
    {
        state = shared.wait(state, None);
    }

    state.tickets.remove(&id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use watch_tower_platform::test_support::in_time;

    fn shared() -> Arc<Shared> {
        let (shared, receiver) = shared_and_requests();
        // The receiver is leaked so that sending works in these tests.
        std::mem::forget(receiver);
        shared
    }

    fn shared_and_requests() -> (Arc<Shared>, Requests) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let name = ipc::EndpointName {
            protocol: "watch-tower-test".to_owned(),
            scope: format!(
                "server-{}-{}",
                ipc::test_process_number().expect("process number"),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ),
        };

        let ipc::Bind::Bound(listener) = ipc::bind(&name).expect("bind") else {
            panic!("already running");
        };

        #[cfg(target_os = "macos")]
        let closer = listener.closer();
        drop(listener);
        let (sender, receiver) = async_channel::unbounded();
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            requests: sender,
            #[cfg(target_os = "macos")]
            closer,
        });

        (shared, receiver)
    }

    fn pending(shared: &Arc<Shared>, wait_until_closed: bool) -> PendingRequest {
        let mut state = shared.lock();
        state.next_ticket += 1;
        let id = state.next_ticket;
        state.tickets.insert(
            id,
            Ticket {
                phase: Phase::Pending,
                abandoned: false,
                files_closed: false,
            },
        );

        drop(state);
        PendingRequest {
            paths: Vec::new(),
            new_window: true,
            wait_until_closed,
            activation_token: None,
            too_many_files: None,
            shared: Arc::clone(shared),
            ticket: Some(id),
        }
    }

    const fn valid(wait_until_closed: bool) -> Valid {
        Valid {
            paths: Vec::new(),
            new_window: true,
            wait_until_closed,
            activation_token: None,
            too_many_files: None,
        }
    }

    fn phase(shared: &Shared, id: u64) -> Option<Phase> {
        shared
            .lock()
            .tickets
            .get(&id)
            .map(|ticket| ticket.phase.clone())
    }

    #[test]
    fn a_request_not_started_in_time_is_cancelled_and_the_server_busy_until_the_ui_sees_it() {
        let shared = shared();
        let request = pending(&shared, false);
        let id = request.ticket.expect("ticket");
        let now = Instant::now();
        let (status, _, waiting) = wait_for_answer(&shared, id, false, now, now + limits::RESPONSE);
        assert_eq!((status, waiting), (Some(Status::NotOpened), None));
        assert_eq!(phase(&shared, id), Some(Phase::Cancelled));

        let (status, detail, _) = carry_out(&shared, valid(false));
        assert_eq!(status, Some(Status::NotOpened));
        assert_eq!(detail, "the window is busy", "refused at once");

        assert!(matches!(request.start(), Start::Cancelled));
        assert_eq!(shared.lock().refusal(), None);
        assert_eq!(phase(&shared, id), None);
    }

    #[test]
    fn a_started_request_is_never_cancelled() {
        let shared = shared();
        let Start::Started(active) = pending(&shared, false).start() else {
            panic!("not started");
        };

        let id = active.ticket.expect("ticket");
        let now = Instant::now();
        let (status, _, waiting) = wait_for_answer(&shared, id, false, now, now);
        assert_eq!((status, waiting), (None, None), "the client isn't answered");
        assert_eq!(phase(&shared, id), Some(Phase::Started));

        drop(active.opened());
        assert_eq!(phase(&shared, id), None);
        assert_eq!(shared.lock().refusal(), None);
    }

    #[test]
    fn a_server_shutting_down_starts_nothing() {
        let shared = shared();
        let request = pending(&shared, false);
        let id = request.ticket.expect("ticket");
        shared.change(|state| state.shutting_down = true);
        assert!(matches!(request.start(), Start::ShuttingDown));
        assert!(matches!(
            phase(&shared, id),
            Some(Phase::Answered(Status::ShuttingDown, _))
        ));

        let request = pending(&shared, false);
        shared.change(|state| state.shutting_down = false);
        let Start::Started(active) = request.start() else {
            panic!("not started");
        };

        let id = active.ticket.expect("ticket");
        shared.change(|state| state.shutting_down = true);
        drop(active.opened());
        assert!(
            matches!(
                phase(&shared, id),
                Some(Phase::Answered(Status::ShuttingDown, _))
            ),
            "never OPENED once shutting down"
        );
    }

    #[test]
    fn a_pending_request_is_answered_once_the_server_shuts_down() {
        let (shared, requests) = shared_and_requests();
        let connection = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || carry_out(&shared, valid(false)))
        };

        let _pending = in_time(move || requests.recv_blocking().expect("a request")).expect("arrives in time");
        let started = Instant::now();
        shared.change(|state| state.shutting_down = true);
        let (status, _, waiting) =
            in_time(move || connection.join().expect("connection thread")).expect("ends in time");

        assert_eq!(status, Some(Status::ShuttingDown));
        assert_eq!(waiting, None);
        assert!(
            started.elapsed() < limits::START,
            "answered without waiting to start"
        );
        assert!(shared.lock().tickets.is_empty());
    }

    #[test]
    fn dropping_a_pending_request_answers_it() {
        let shared = shared();
        let request = pending(&shared, false);
        let id = request.ticket.expect("ticket");
        drop(request);
        assert!(matches!(
            phase(&shared, id),
            Some(Phase::Answered(Status::ShuttingDown, _))
        ));
    }

    #[test]
    fn dropping_a_cancelled_request_ends_the_busy_state() {
        let shared = shared();
        let request = pending(&shared, false);
        let id = request.ticket.expect("ticket");
        shared.change(|state| {
            if let Some(ticket) = state.tickets.get_mut(&id) {
                ticket.phase = Phase::Cancelled;
            }

            state.busy.insert(id);
        });

        drop(request);
        let state = shared.lock();
        let tickets = state.tickets.len();
        let busy = state.busy.len();
        drop(state);
        assert_eq!((tickets, busy), (0, 0));
    }

    #[test]
    fn dropping_the_guard_ends_the_wait() {
        let shared = shared();
        let Start::Started(active) = pending(&shared, true).start() else {
            panic!("not started");
        };

        let id = active.ticket.expect("ticket");
        let guard = active.opened();
        assert!(guard.is_waited_on());
        assert!(matches!(
            phase(&shared, id),
            Some(Phase::Answered(Status::Opened, _))
        ));

        let waiting = Arc::clone(&shared);
        let waiter = thread::spawn(move || wait_until_closed(&waiting, id));
        drop(guard);
        in_time(move || waiter.join().expect("waiter")).expect("ends in time");
        assert_eq!(phase(&shared, id), None);
    }

    #[test]
    fn files_closed_before_the_answer_is_read_still_count_as_opened() {
        let shared = shared();
        let Start::Started(active) = pending(&shared, true).start() else {
            panic!("not started");
        };

        let id = active.ticket.expect("ticket");
        drop(active.opened());
        let now = Instant::now();
        let (status, _, waiting) = wait_for_answer(&shared, id, true, now, now);
        assert_eq!((status, waiting), (Some(Status::Opened), Some(id)));
        let waiting = Arc::clone(&shared);
        in_time(move || wait_until_closed(&waiting, id)).expect("ends in time");
        assert!(shared.lock().tickets.is_empty());
    }

    #[test]
    fn an_unanswered_request_is_not_opened() {
        let shared = shared();
        let Start::Started(active) = pending(&shared, false).start() else {
            panic!("not started");
        };

        let id = active.ticket.expect("ticket");
        drop(active);
        assert!(matches!(
            phase(&shared, id),
            Some(Phase::Answered(Status::NotOpened, _))
        ));
    }

    fn request(paths: Vec<Vec<u8>>) -> OpenRequest {
        OpenRequest {
            paths,
            ..OpenRequest::default()
        }
    }

    #[test]
    fn requests_that_break_a_rule_are_refused() {
        let absolute = crate::to_wire(&std::path::absolute("a.log").expect("absolute"));
        assert!(validate(&request(vec![absolute.clone()])).is_ok());
        let waiting = OpenRequest {
            wait_until_closed: true,
            ..request(vec![absolute.clone()])
        };

        assert!(
            validate(&waiting).is_ok(),
            "a client may wait for tabs in the current window"
        );

        let relative = crate::to_wire(std::path::Path::new("a.log"));
        assert!(validate(&request(vec![relative])).is_err());
        assert!(validate(&request(vec![absolute; MAX_PATHS + 1])).is_err());
    }

    #[test]
    fn only_tokens_that_wayland_can_carry_are_kept() {
        assert_eq!(activation_token(""), None);
        assert_eq!(activation_token("kwin-12"), Some("kwin-12".to_owned()));
        assert_eq!(activation_token("a\0b"), None, "not a C string");
        assert_eq!(
            activation_token(&"t".repeat(MAX_ACTIVATION_TOKEN + 1)),
            None
        );
    }
}
