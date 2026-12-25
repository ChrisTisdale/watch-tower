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

//! Where a log's text comes from, and reading it.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Where a log's text comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogSource {
    /// A file on disk.
    File(PathBuf),
}

/// The size and modification time of a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceFacts {
    /// The bytes written so far.
    pub len: u64,
    /// When it last changed, if known.
    pub modified: Option<SystemTime>,
}

/// A log opened for reading.
#[derive(Debug)]
pub enum SourceReader {
    /// An open file.
    File(File),
}

impl LogSource {
    /// The path of a file.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::File(path) => path,
        }
    }

    /// Opens the log for reading.
    ///
    /// # Errors
    /// Returns the error of [`crate::open_regular_file`].
    pub fn open(&self) -> io::Result<SourceReader> {
        match self {
            Self::File(path) => crate::open_regular_file(path).map(SourceReader::File),
        }
    }

    /// The log's size and modification time, if they can be read.
    #[must_use]
    pub fn facts(&self) -> Option<SourceFacts> {
        match self {
            Self::File(path) => std::fs::metadata(path).ok().map(|metadata| SourceFacts {
                len: metadata.len(),
                modified: metadata.modified().ok(),
            }),
        }
    }
}

impl From<PathBuf> for LogSource {
    fn from(path: PathBuf) -> Self {
        Self::File(path)
    }
}

impl From<&Path> for LogSource {
    fn from(path: &Path) -> Self {
        Self::File(path.to_path_buf())
    }
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read(buf),
        }
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Self::File(file) => file.seek(pos),
        }
    }
}
