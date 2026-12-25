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

//! What the tests of this crate and of those that use it share.

use std::sync::mpsc::{self, RecvTimeoutError};
#[cfg(test)]
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// How long a test waits for something that should happen at once.
pub const TIME_LIMIT: Duration = Duration::from_secs(10);

/// Does `work`, which may block, in a thread of its own, so that a test fails
/// instead of hanging.
///
/// # Errors
/// Returns an error if `work` panics or isn't done within [`TIME_LIMIT`].
pub fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, RecvTimeoutError> {
    let (done, result) = mpsc::channel();
    thread::spawn(move || done.send(work()));
    result.recv_timeout(TIME_LIMIT)
}

/// Keeps tests that start processes apart from those that need a socket or a
/// lock to be closed at once: a process being started holds copies of this
/// one's descriptors for a moment.
#[cfg(test)]
pub fn no_other_processes() -> MutexGuard<'static, ()> {
    static PROCESSES: Mutex<()> = Mutex::new(());
    PROCESSES.lock().unwrap_or_else(PoisonError::into_inner)
}
