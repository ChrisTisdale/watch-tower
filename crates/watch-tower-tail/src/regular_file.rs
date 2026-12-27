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

//! Opening files to read: regular files only, without blocking.

use snafu::Snafu;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// The error inside the [`io::Error`] for a path that is not a regular file.
#[derive(Debug, Clone, PartialEq, Eq, Snafu)]
#[snafu(display("not a regular file"))]
pub struct NotRegularFile;

fn not_regular_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, NotRegularFile)
}

/// Why a file can't be read, for the UI to explain in the user's language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadProblem {
    /// The file doesn't exist.
    NotFound,
    /// The file can't be opened for reading.
    PermissionDenied,
    /// The path is a folder, device or pipe, not a regular file.
    NotRegularFile,
    /// Any other error; its text is shown as it is.
    Other,
}

impl ReadProblem {
    /// Classifies an error from opening or reading a file.
    #[must_use]
    pub fn of(err: &io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            _ if matches!(err.get_ref(), Some(inner) if inner.is::<NotRegularFile>()) => Self::NotRegularFile,
            _ => Self::Other,
        }
    }
}

/// Opens `path` for reading only if it is a regular file.
///
/// Opening a FIFO for reading blocks until a writer appears, and devices can
/// return endless data, so both would hang or exhaust the viewer. On Unix the
/// file is opened without blocking and checked through the opened handle, so
/// swapping the path for a FIFO between the check and the open has no effect.
///
/// # Errors
/// Returns the open error, or an [`io::ErrorKind::InvalidInput`] error
/// holding [`NotRegularFile`] if `path` is not a regular file.
pub fn open_regular_file(path: &Path) -> io::Result<File> {
    let file = open_without_blocking(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(not_regular_file())
    }
}

#[cfg(unix)]
fn open_without_blocking(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    // O_NONBLOCK has no effect on reads from regular files.
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_without_blocking(path: &Path) -> io::Result<File> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(not_regular_file());
    }

    OpenOptions::new().read(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::{ReadProblem, open_regular_file};
    use std::io::ErrorKind;

    #[test]
    fn opens_regular_files_and_rejects_directories() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("regular.log");
        std::fs::write(&path, "line\n").expect("write file");
        assert!(open_regular_file(&path).is_ok());

        let err = open_regular_file(tmp.path()).expect_err("directory is rejected");
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert_eq!(ReadProblem::of(&err), ReadProblem::NotRegularFile);
        let missing = open_regular_file(&tmp.path().join("missing")).expect_err("missing file");
        assert_eq!(ReadProblem::of(&missing), ReadProblem::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_fifo_without_blocking() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("fifo");
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let status = std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .expect("run mkfifo");

            assert!(status.success(), "mkfifo failed: {status}");
            done.send(open_regular_file(&path)).expect("send");
        });

        let err = result
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("doesn't block")
            .expect_err("FIFO is rejected");

        assert_eq!(err.kind(), ErrorKind::InvalidInput);
    }
}
