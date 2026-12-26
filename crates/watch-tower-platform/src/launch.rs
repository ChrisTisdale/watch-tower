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

//! How the process relates to the one that started it: reaching its terminal,
//! and starting a process that outlives it.

use std::ffi::OsString;
use std::io;
use std::process::{Command, Stdio};

/// Connects to the terminal this process was started from, if any. Returns
/// whether whatever started it may be waiting for it to finish, so that it is
/// worth detaching.
///
/// Unix processes share their parent's terminal already. There, only a
/// process started by the system itself, as Finder does with an application
/// bundle, has nothing waiting for it.
#[cfg(unix)]
#[must_use]
pub fn connect() -> bool {
    std::os::unix::process::parent_id() != 1
}

/// Connects to the terminal this process was started from, if any. Returns
/// whether whatever started it may be waiting for it to finish, so that it is
/// worth detaching.
///
/// Windows gives a graphical application no console, so its output is lost
/// until it attaches to the one of its parent. Explorer has none.
#[cfg(windows)]
#[must_use]
pub fn connect() -> bool {
    windows::attach_parent_console()
}

/// Runs this executable again with `args`, in a process that keeps running
/// when this one or its terminal goes away.
///
/// It has no input or output, and runs in the root folder, so that it doesn't
/// keep the terminal's folder in use: `args` must give absolute paths.
///
/// # Errors
/// Returns the error if the executable can't be found or started.
pub fn spawn_detached(args: impl IntoIterator<Item = OsString>) -> io::Result<()> {
    let mut command = Command::new(executable()?);
    command.args(args);
    detach(&mut command);
    let child = command.spawn()?;
    tracing::debug!(pid = child.id(), "Started a detached process");
    Ok(())
}

/// macOS finds the application bundle from the path the executable is started
/// by, so a link to it, such as one on `PATH`, has to be resolved.
#[cfg(target_os = "macos")]
fn executable() -> io::Result<std::path::PathBuf> {
    std::env::current_exe().and_then(|p| p.canonicalize())
}

#[cfg(not(target_os = "macos"))]
fn executable() -> io::Result<std::path::PathBuf> {
    std::env::current_exe()
}

pub(crate) fn detach(command: &mut Command) {
    if let Ok(exe) = std::env::current_exe()
        && let Some(root) = exe.ancestors().last()
    {
        command.current_dir(root);
    }

    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    separate(command);
}

/// Puts the child in a process group of its own, which the terminal's Ctrl+C
/// and hang-up signals don't reach.
#[cfg(unix)]
fn separate(command: &mut Command) {
    std::os::unix::process::CommandExt::process_group(command, 0);
}

/// Keeps the child off this process's console and its output, which a pipe's
/// reader would otherwise wait for.
#[cfg(windows)]
fn separate(command: &mut Command) {
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};

    windows::keep_standard_handles();
    std::os::windows::process::CommandExt::creation_flags(command, DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "the console is only reachable through the Windows API"
)]
mod windows {
    use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };

    const STANDARD_HANDLES: [STD_HANDLE; 3] = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];

    /// Returns whether the parent process has a console.
    pub fn attach_parent_console() -> bool {
        // Attaching may replace the handles, but a redirected one must stay.
        let redirected = STANDARD_HANDLES.map(|id| (id, standard_handle(id)));
        // SAFETY: takes no pointers; fails without a console to attach to.
        let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
        for (id, handle) in redirected {
            if let Some(handle) = handle {
                // SAFETY: the handle was this process's own for the same use.
                unsafe { SetStdHandle(id, handle) };
            }
        }

        attached
    }

    /// Stops child processes from inheriting the standard handles.
    pub fn keep_standard_handles() {
        for handle in STANDARD_HANDLES.into_iter().filter_map(standard_handle) {
            // SAFETY: the handle is open; only its inheritance changes.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }

    fn standard_handle(id: STD_HANDLE) -> Option<HANDLE> {
        // SAFETY: takes no pointers; returns null or an invalid handle if unset.
        let handle = unsafe { GetStdHandle(id) };
        (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(handle)
    }
}
