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

//! Reading whole lines for the clipboard.
//!
//! A [`LineCopy`] is planned from the index on the UI thread, holds only a
//! byte offset per range, and is read on a background thread with a limit on
//! how much text it may return.

use crate::decoding_reader::DecodingReader;
use crate::encoding::TextEncoding;
use crate::file_index::read_line_capped;
use crate::log_reads::ReadControl;
use crate::source::LogSource;
use snafu::{ResultExt as _, Snafu};
use std::io::{self, BufReader, Seek, SeekFrom};
use tracing::trace;

/// The most text one copy puts on the clipboard.
pub const MAX_COPY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineSpan {
    pub(super) page_start: u64,
    pub(super) skip: usize,
    pub(super) count: usize,
}

/// Lines to read for a copy, made by [`crate::PagedFileIndex::line_copy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineCopy {
    pub(super) source: LogSource,
    pub(super) encoding: TextEncoding,
    pub(super) spans: Vec<LineSpan>,
}

/// Why a copy produced no text.
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(super)))]
pub enum LineCopyError {
    /// The lines add up to more than the limit.
    #[snafu(display("the selected lines are larger than {limit} bytes"))]
    TooLarge {
        /// The limit, in bytes.
        limit: usize,
    },
    /// A line couldn't be read.
    #[snafu(display("failed to read the selected lines"))]
    Io {
        /// The underlying I/O error.
        source: io::Error,
    },
}

impl LineCopy {
    /// The file the lines are read from.
    #[must_use]
    pub fn path(&self) -> &std::path::Path {
        self.source.path()
    }

    /// How many lines the copy reads.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.spans.iter().map(|span| span.count).sum()
    }

    /// Reads each range's lines joined by `\n`, one string per range. Lines
    /// are whole (not cut for display) and decoded lossily. It stops when
    /// `control` is cancelled.
    ///
    /// # Errors
    /// [`LineCopyError::TooLarge`] once the text would pass `limit` bytes, or
    /// [`LineCopyError::Io`] if the file can't be read or the copy was cancelled.
    pub fn read(&self, limit: usize, control: &ReadControl) -> Result<Vec<String>, LineCopyError> {
        trace!(path = %self.source.path().display(), spans = self.spans.len(), "Reading lines for copy");
        let mut file = control.reading(self.source.open().context(IoSnafu)?);
        let mut used = 0usize;
        let mut raw = Vec::new();
        let mut out = Vec::with_capacity(self.spans.len());
        for span in &self.spans {
            if span.count == 0 {
                out.push(String::new());
                continue;
            }

            file.seek(SeekFrom::Start(span.page_start))
                .context(IoSnafu)?;

            let mut reader = BufReader::new(DecodingReader::new(
                &mut file,
                self.encoding,
                span.page_start,
            ));
            for _ in 0..span.skip {
                raw.clear();
                if read_line_capped(&mut reader, &mut raw, Some(0))
                    .context(IoSnafu)?
                    .is_none()
                {
                    break;
                }
            }

            let mut text = String::new();
            for line in 0..span.count {
                raw.clear();
                // Read at most one byte past what is left, so an over-long line
                // is noticed without being buffered whole.
                let room = limit.saturating_sub(used);
                let Some(cut) =
                    read_line_capped(&mut reader, &mut raw, Some(room.saturating_add(1))).context(IoSnafu)?
                else {
                    break;
                };

                let separator = usize::from(line > 0);
                if cut || raw.len() + separator > room {
                    return TooLargeSnafu { limit }.fail();
                }

                if line > 0 {
                    text.push('\n');
                }

                let decoded = String::from_utf8_lossy(&raw);
                text.push_str(&decoded);
                used += decoded.len() + separator;
            }

            out.push(text);
        }

        Ok(out)
    }
}
