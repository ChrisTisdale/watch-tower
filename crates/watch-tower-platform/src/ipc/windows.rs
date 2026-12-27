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

//! A message-mode named pipe, `\\.\pipe\<protocol>-<scope>`.
//!
//! - Only one process can create the first instance of a pipe, so that one is
//!   the server. It always keeps a free instance, so the name stays taken while
//!   it runs, and disappears with the process and its clients' handles.
//! - Pipe names are shared by every user of the machine. The pipe's security
//!   descriptor names this user as its owner and grants access to nobody else,
//!   and a client checks the owner before it sends anything, so that a pipe
//!   another user created first gets no paths.
//! - Windows keeps the bytes of one `WriteFile` together as one message, and a
//!   read never returns bytes of two. A longer message than the buffer fails
//!   the read with `ERROR_MORE_DATA`, with the rest still in the pipe.
//! - Deadlines use overlapped I/O. When one passes, the operation is cancelled
//!   and waited for before its buffer is freed, since the system may still be
//!   writing to it.

#![expect(
    unsafe_code,
    reason = "named pipes are only reachable through the Windows API"
)]

use super::{Bind, ConnectError, EndpointName, HEADER_LEN, ReceiveError, ScopeFacts, stated_len, time_left, timed_out};
use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::ptr;
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, ERROR_SEM_TIMEOUT, GENERIC_READ, GENERIC_WRITE,
    GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    GetLengthSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, SetNamedPipeHandleState,
    WaitNamedPipeW,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, INFINITE, OpenProcessToken,
};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

/// The size of the first read of a message, and of the pipe's buffers.
const BUFFER: usize = 64 * 1024;

pub fn scope_facts() -> ScopeFacts {
    let user = this_user().ok();
    let mut session = 0;
    // SAFETY: the pointer is to a local value.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) } == 0 {
        session = 0;
    }

    ScopeFacts {
        windows_sid: user.as_ref().map_or_else(Vec::new, |user| user.sid.clone()),
        windows_session: session,
        elevated: user.is_some_and(|user| user.elevated),
        ..ScopeFacts::default()
    }
}

pub const fn has_display() -> bool {
    true
}

fn last_error() -> u32 {
    // SAFETY: takes no arguments.
    unsafe { GetLastError() }
}

fn os_error(code: u32) -> io::Error {
    io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(i32::MAX))
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn pipe_name(name: &EndpointName) -> Vec<u16> {
    wide(&format!(r"\\.\pipe\{}-{}", name.protocol, name.scope))
}

/// Takes ownership of a handle a call returned, if it is valid.
fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: the handle is valid and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Frees memory that the system allocated with `LocalAlloc` when dropped.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the memory came from the system and is freed once.
            unsafe { LocalFree(self.0) };
        }
    }
}

struct User {
    sid: Vec<u8>,
    sid_string: String,
    elevated: bool,
}

fn token_information(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
    let mut len = 0;
    // SAFETY: a null buffer of size 0 only asks for the size.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            ptr::null_mut(),
            0,
            &raw mut len,
        )
    };

    // `u64` keeps the structures that the buffer holds aligned.
    let mut buffer = vec![0_u64; usize::try_from(len).unwrap_or_default().div_ceil(8)];
    // SAFETY: the buffer holds at least `len` bytes.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            buffer.as_mut_ptr().cast(),
            len,
            &raw mut len,
        )
    };

    if ok == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(buffer)
}

fn sid_bytes(sid: PSID) -> Vec<u8> {
    // SAFETY: the SID is valid; its length says how many bytes it has.
    let len = usize::try_from(unsafe { GetLengthSid(sid) }).unwrap_or_default();
    // SAFETY: the SID is `len` bytes long.
    unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), len) }.to_vec()
}

fn this_user() -> io::Result<User> {
    let mut token = ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing, and the pointer is to a local value.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let token = owned(token)?;
    let buffer = token_information(&token, TokenUser)?;
    // SAFETY: the system wrote a `TOKEN_USER` at the start of the aligned buffer.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut string = ptr::null_mut();
    // SAFETY: the SID is valid while the buffer lives, and the pointer is to a local value.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut string) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let string = Local(string.cast());
    // SAFETY: the system returned a string that ends with a zero.
    let sid_string = unsafe {
        let start = string.0.cast::<u16>();
        let mut len = 0;
        while *start.add(len) != 0 {
            len += 1;
        }

        String::from_utf16_lossy(std::slice::from_raw_parts(start, len))
    };

    let elevated = token_information(&token, TokenElevation)
        // SAFETY: the system wrote a `TOKEN_ELEVATION` at the start of the buffer.
        .is_ok_and(|buffer| unsafe { (*buffer.as_ptr().cast::<TOKEN_ELEVATION>()).TokenIsElevated } != 0);

    Ok(User {
        sid: sid_bytes(sid),
        sid_string,
        elevated,
    })
}

/// The user owns the pipe and has full access to it, and nobody else has any.
/// An elevated server's pipe is labelled with high integrity, so that a process
/// that isn't elevated can't reach it.
fn security_descriptor(user: &User) -> String {
    let sid = &user.sid_string;
    let label = if user.elevated {
        "S:(ML;;NWNRNX;;;HI)"
    } else {
        ""
    };

    format!("O:{sid}G:{sid}D:P(A;;GA;;;{sid}){label}")
}

/// An instance of the pipe, and the event its overlapped operations signal.
#[derive(Debug)]
struct Pipe {
    handle: OwnedHandle,
    event: OwnedHandle,
}

enum Completion {
    Done(u32),
    MoreData(u32),
    Failed(u32),
    TimedOut,
}

impl Pipe {
    fn new(handle: OwnedHandle) -> io::Result<Self> {
        // SAFETY: no name and no security attributes; a manual-reset event.
        let event = owned(unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) })?;
        Ok(Self { handle, event })
    }

    fn raw(&self) -> HANDLE {
        self.handle.as_raw_handle()
    }

    /// Starts an overlapped operation with `start` and waits until it ends or
    /// `deadline` passes. The `OVERLAPPED` and any buffer the operation uses
    /// stay in place until it has ended, also when it is cancelled.
    fn complete(&self, deadline: Option<Instant>, start: impl FnOnce(*mut OVERLAPPED) -> i32) -> Completion {
        let mut overlapped = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..OVERLAPPED::default()
        };

        if start(&raw mut overlapped) == 0 {
            match last_error() {
                ERROR_IO_PENDING => {}
                ERROR_MORE_DATA => return self.result(&overlapped, Completion::MoreData),
                code => return Completion::Failed(code),
            }
        }

        // At least 1 ms, as 0 would only poll.
        let timeout = deadline.map_or(INFINITE, |deadline| {
            time_left(deadline).map_or(1, |left| {
                u32::try_from(left.as_millis().max(1)).unwrap_or(INFINITE - 1)
            })
        });

        let mut transferred = 0;
        // SAFETY: the handle and the `OVERLAPPED` of the operation are valid.
        let ok = unsafe {
            GetOverlappedResultEx(
                self.raw(),
                &raw const overlapped,
                &raw mut transferred,
                timeout,
                0,
            )
        };

        if ok != 0 {
            return Completion::Done(transferred);
        }

        match last_error() {
            ERROR_MORE_DATA => Completion::MoreData(transferred),
            WAIT_TIMEOUT | ERROR_SEM_TIMEOUT => {
                // SAFETY: as above. Waiting afterwards lets the operation end
                // before its buffer and `OVERLAPPED` go away.
                unsafe {
                    CancelIoEx(self.raw(), &raw const overlapped);
                    GetOverlappedResult(self.raw(), &raw const overlapped, &raw mut transferred, 1);
                }

                Completion::TimedOut
            }
            code => Completion::Failed(code),
        }
    }

    /// The result of an operation that ended at once.
    fn result(&self, overlapped: &OVERLAPPED, done: fn(u32) -> Completion) -> Completion {
        let mut transferred = 0;
        // SAFETY: the operation has ended; this only reads its result.
        unsafe { GetOverlappedResult(self.raw(), overlapped, &raw mut transferred, 1) };
        done(transferred)
    }

    fn read(&self, buffer: &mut [u8], deadline: Option<Instant>) -> Completion {
        let len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let start = buffer.as_mut_ptr();
        // SAFETY: the buffer is writable for `len` bytes and outlives the operation.
        self.complete(deadline, |overlapped| unsafe {
            ReadFile(self.raw(), start, len, ptr::null_mut(), overlapped)
        })
    }
}

#[derive(Debug)]
pub struct Listener {
    name: Vec<u16>,
    security: String,
    spare: Option<Pipe>,
}

/// Creates an instance of the pipe. Only the first may use
/// `FILE_FLAG_FIRST_PIPE_INSTANCE`, which fails if the pipe exists.
fn create_instance(name: &[u16], security: &str, first: bool) -> io::Result<Pipe> {
    let sddl = wide(security);
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the string ends with a zero, and the pointer is to a local value.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut descriptor,
            ptr::null_mut(),
        )
    };

    if converted == 0 {
        return Err(io::Error::last_os_error());
    }

    let descriptor = Local(descriptor);
    let attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or_default(),
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };

    let first_flag = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        0
    };

    let buffer = u32::try_from(BUFFER).unwrap_or_default();
    // SAFETY: the name ends with a zero, and the attributes live for the call.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first_flag,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            buffer,
            buffer,
            0,
            &raw const attributes,
        )
    };

    Pipe::new(owned(handle)?)
}

pub fn bind(name: &EndpointName) -> io::Result<Bind> {
    let user = this_user()?;
    let security = security_descriptor(&user);
    let name = pipe_name(name);
    match create_instance(&name, &security, true) {
        Ok(spare) => Ok(Bind::Bound(super::Listener(Listener {
            name,
            security,
            spare: Some(spare),
        }))),
        Err(err) if err.raw_os_error() == i32::try_from(ERROR_ACCESS_DENIED).ok() => Ok(Bind::AlreadyRunning),
        Err(err) => Err(err),
    }
}

/// Why an instance didn't end up connected.
enum Accepted {
    /// The client went away before it was connected.
    Gone,
    Failed(io::Error),
}

impl Listener {
    /// A pipe has no queue of waiting clients: one can connect only to a free
    /// instance. The next one is therefore created before the connected one is
    /// passed on.
    ///
    /// The pipe's name stays taken only while an instance of it is open, so
    /// that no other process becomes the server. An instance is therefore
    /// never closed before another one exists: one that failed to connect is
    /// freed and kept for the next client, and a connected one holds the name
    /// while it is served if no spare could be made.
    pub fn accept(&mut self) -> io::Result<Connection> {
        loop {
            let pipe = match self.spare.take() {
                Some(pipe) => pipe,
                None => create_instance(&self.name, &self.security, false)?,
            };

            // SAFETY: the pipe is valid for as long as the operation runs.
            let connected = pipe.complete(None, |overlapped| unsafe {
                ConnectNamedPipe(pipe.raw(), overlapped)
            });

            let failed = match connected {
                Completion::Done(_) | Completion::Failed(ERROR_PIPE_CONNECTED) => None,
                // The client has already gone; wait for the next one.
                Completion::Failed(ERROR_NO_DATA) => Some(Accepted::Gone),
                Completion::Failed(code) => Some(Accepted::Failed(os_error(code))),
                Completion::MoreData(_) | Completion::TimedOut => Some(Accepted::Failed(timed_out())),
            };

            if let Some(failed) = failed {
                // SAFETY: the pipe is a valid server end of the pipe.
                unsafe { DisconnectNamedPipe(pipe.raw()) };
                self.spare = Some(pipe);
                match failed {
                    Accepted::Gone => continue,
                    Accepted::Failed(err) => return Err(err),
                }
            }

            match create_instance(&self.name, &self.security, false) {
                Ok(spare) => self.spare = Some(spare),
                Err(err) => tracing::warn!(error = %err, "Couldn't make the next instance of the pipe yet"),
            }

            return Ok(Connection {
                pipe,
                client: false,
            });
        }
    }
}

#[derive(Debug)]
pub struct Connection {
    pipe: Pipe,
    client: bool,
}

pub fn connect(name: &EndpointName, deadline: Instant) -> Result<Connection, ConnectError> {
    let name = pipe_name(name);
    let handle = loop {
        // SAFETY: the name ends with a zero. The client is identified to the
        // owner only, so that a false owner can't act as this user.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                ptr::null_mut(),
            )
        };

        if handle != INVALID_HANDLE_VALUE {
            break owned(handle).map_err(ConnectError::Io)?;
        }

        match last_error() {
            ERROR_FILE_NOT_FOUND => return Err(ConnectError::NoServer),
            ERROR_PIPE_BUSY => {
                let left = time_left(deadline).ok_or(ConnectError::TimedOut)?;
                // At least 1 ms, as 0 means the pipe's default.
                let wait = u32::try_from(left.as_millis().max(1)).unwrap_or(u32::MAX);
                // SAFETY: the name ends with a zero. Another client may still be
                // faster, so the loop tries again either way.
                unsafe { WaitNamedPipeW(name.as_ptr(), wait) };
            }
            code => return Err(ConnectError::Io(os_error(code))),
        }
    };

    let mode = PIPE_READMODE_MESSAGE;
    // SAFETY: the handle is valid, and the mode is a local value.
    if unsafe {
        SetNamedPipeHandleState(
            handle.as_raw_handle(),
            &raw const mode,
            ptr::null(),
            ptr::null(),
        )
    } == 0
    {
        return Err(ConnectError::Io(io::Error::last_os_error()));
    }

    Ok(Connection {
        pipe: Pipe::new(handle).map_err(ConnectError::Io)?,
        client: true,
    })
}

impl Connection {
    /// Exactly one `WriteFile`, as two would make two messages.
    pub fn send(&self, frame: &[u8], deadline: Instant) -> io::Result<()> {
        let len = u32::try_from(frame.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let start = frame.as_ptr();
        let pipe = &self.pipe;
        // SAFETY: the frame is readable for `len` bytes and outlives the operation.
        match pipe.complete(Some(deadline), |overlapped| unsafe {
            WriteFile(pipe.raw(), start, len, ptr::null_mut(), overlapped)
        }) {
            Completion::Done(written) if written == len => Ok(()),
            Completion::Done(_) | Completion::MoreData(_) => Err(io::Error::from(io::ErrorKind::WriteZero)),
            Completion::Failed(code) => Err(os_error(code)),
            Completion::TimedOut => Err(timed_out()),
        }
    }

    pub fn receive(&self, limit: usize, deadline: Option<Instant>) -> Result<Vec<u8>, ReceiveError> {
        let mut buffer = vec![0; BUFFER.min(limit.saturating_add(HEADER_LEN))];
        let total = match self.pipe.read(&mut buffer, deadline) {
            Completion::Done(read) => usize::try_from(read).unwrap_or_default(),
            Completion::MoreData(read) => self.read_rest(&mut buffer, read, limit, deadline)?,
            Completion::Failed(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA) => {
                return Err(ReceiveError::Closed);
            }
            Completion::Failed(code) => return Err(ReceiveError::Io(os_error(code))),
            Completion::TimedOut => return Err(ReceiveError::TimedOut),
        };

        // The header is a check here: the message must be as long as it says.
        let header = buffer
            .first_chunk::<HEADER_LEN>()
            .copied()
            .ok_or(ReceiveError::BadLength)?;

        let len = stated_len(header, limit)?;
        if total != len + HEADER_LEN {
            return Err(ReceiveError::BadLength);
        }

        buffer.truncate(total);
        buffer.drain(..HEADER_LEN);
        Ok(buffer)
    }

    /// Reads the rest of a message that didn't fit the first buffer, into a
    /// buffer as large as its header says.
    fn read_rest(
        &self,
        buffer: &mut Vec<u8>,
        read: u32,
        limit: usize,
        deadline: Option<Instant>,
    ) -> Result<usize, ReceiveError> {
        let filled = usize::try_from(read).unwrap_or_default();
        let header = buffer
            .first_chunk::<HEADER_LEN>()
            .copied()
            .ok_or(ReceiveError::BadLength)?;

        let full = stated_len(header, limit)? + HEADER_LEN;
        if full <= filled {
            return Err(ReceiveError::BadLength);
        }

        buffer.resize(full, 0);
        let rest = buffer.get_mut(filled..).ok_or(ReceiveError::BadLength)?;
        match self.pipe.read(rest, deadline) {
            Completion::Done(read) => Ok(filled + usize::try_from(read).unwrap_or_default()),
            // The buffer is as long as the header says, and there is still more.
            Completion::MoreData(_) => Err(ReceiveError::BadLength),
            Completion::Failed(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA) => {
                Err(ReceiveError::Truncated)
            }
            Completion::Failed(code) => Err(ReceiveError::Io(os_error(code))),
            Completion::TimedOut => Err(ReceiveError::TimedOut),
        }
    }

    /// A client checks that the pipe's owner is this user before it sends
    /// anything. The server relies on the pipe's security descriptor.
    pub fn peer_is_this_user(&self) -> io::Result<bool> {
        if !self.client {
            return Ok(true);
        }

        let mut owner: PSID = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the handle is valid; the owner points into the descriptor,
        // which is freed after it is read.
        let result = unsafe {
            GetSecurityInfo(
                self.pipe.raw(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &raw mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &raw mut descriptor,
            )
        };

        if result != 0 {
            return Err(os_error(result));
        }

        let descriptor = Local(descriptor);
        let same = !owner.is_null() && sid_bytes(owner) == this_user()?.sid;
        drop(descriptor);
        Ok(same)
    }

    /// Lets the server's process take the foreground for its window.
    pub fn allow_foreground(&self) {
        if !self.client {
            return;
        }

        let mut process = 0;
        // SAFETY: the handle is valid, and the pointer is to a local value.
        if unsafe { GetNamedPipeServerProcessId(self.pipe.raw(), &raw mut process) } == 0 {
            tracing::debug!(error = %io::Error::last_os_error(), "Couldn't find the server's process");
            return;
        }

        // SAFETY: takes no pointers.
        if unsafe { AllowSetForegroundWindow(process) } == 0 {
            tracing::debug!(error = %io::Error::last_os_error(), "Couldn't let the server take the foreground");
        }
    }
}
