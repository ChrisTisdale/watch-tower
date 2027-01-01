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

//! Reading, indexing and following log files as they grow, without the UI.

pub mod decoding_reader;
pub mod encoding;
pub mod file_index;
pub mod line_copy;
pub mod line_ends;
pub mod line_text;
pub mod log_reads;
pub mod regular_file;
pub mod source;
pub mod tail_state;
pub mod watcher;

pub use decoding_reader::DecodingReader;
pub use encoding::{EncodingChoice, LegacyEncoding, TextEncoding};
pub use file_index::PagedFileIndex;
pub use line_copy::{LineCopy, LineCopyError, MAX_COPY_BYTES};
pub use line_ends::{LineCount, LineEnds};
pub use line_text::DisplayLine;
pub use log_reads::{LogReads, ReadControl, ReadGuard, ReadKind, ReadSlot, STALLED_AFTER};
pub use regular_file::{NotRegularFile, ReadProblem, open_regular_file};
pub use source::{LogSource, SourceFacts, SourceReader};

/// `n` as a file offset, saturating at `u64::MAX`.
#[must_use]
pub fn to_offset(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

#[must_use]
pub(crate) fn error_field<'a>(error: &'a (dyn std::error::Error + 'static)) -> &'a (dyn std::error::Error + 'static) {
    error
}
