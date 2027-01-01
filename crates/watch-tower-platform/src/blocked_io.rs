/*
 * watch-tower
 * Copyright (C) 2027 Chris Tisdale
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

//! Ending the I/O another thread is blocked in, where the system can.

use std::thread::JoinHandle;

/// Whether [`cancel_blocked_io`] can do anything on this system.
pub const CAN_CANCEL_BLOCKED_IO: bool = cfg!(windows);

/// Asks the system to end the read, open or other synchronous I/O that
/// `thread` is blocked in. Returns whether there was any. It doesn't wait for
/// the I/O to end, which may still finish normally.
///
/// It ends whatever the thread is doing at that moment, so use it only on a
/// thread whose whole work is to be given up.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "blocked I/O can only be cancelled through the Windows API"
)]
#[must_use]
pub fn cancel_blocked_io<T>(thread: &JoinHandle<T>) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::System::IO::CancelSynchronousIo;

    // SAFETY: takes no pointers; `thread` keeps its handle open, with every access right.
    unsafe { CancelSynchronousIo(thread.as_raw_handle()) != 0 }
}

/// Asks the system to end the I/O that `thread` is blocked in. This system
/// can't, so it does nothing and returns `false`.
#[cfg(not(windows))]
#[must_use]
pub const fn cancel_blocked_io<T>(_thread: &JoinHandle<T>) -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_blocked_read_ends_when_it_is_cancelled() {
        let (mut reader, _writer) = std::io::pipe().expect("create a pipe");
        let (done, ended) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let read = reader.read(&mut [0; 1]);
            done.send(read.map_err(|err| err.raw_os_error()))
                .expect("send the result");
        });

        let mut cancelled = false;
        let read = (0..1000)
            .find_map(|_| {
                cancelled |= cancel_blocked_io(&thread);
                ended.recv_timeout(Duration::from_millis(10)).ok()
            })
            .expect("the read ends");

        assert!(cancelled);
        assert_eq!(
            read,
            Err(Some(
                windows_sys::Win32::Foundation::ERROR_OPERATION_ABORTED.cast_signed()
            ))
        );
        thread.join().expect("the thread ends");
    }

    #[test]
    fn a_thread_without_io_has_nothing_to_cancel() {
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::spawn(move || stopped.recv().is_err());
        assert!(!cancel_blocked_io(&thread));
        drop(stop);
        assert!(thread.join().expect("the thread ends"));
    }
}
