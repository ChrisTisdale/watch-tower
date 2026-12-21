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

//! Reading, indexing and following log files as they grow, without the UI.

pub mod file_index;
pub mod line_copy;
pub mod line_text;
pub mod regular_file;
pub mod tail_state;
pub mod watcher;

pub use file_index::PagedFileIndex;
pub use line_copy::{LineCopy, LineCopyError, MAX_COPY_BYTES};
pub use line_text::DisplayLine;
pub use regular_file::{NotRegularFile, ReadProblem, open_regular_file};

/// `n` as a file offset, saturating at `u64::MAX`.
#[must_use]
pub fn to_offset(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// An error as a log field, so its causes are written too: as
/// `error = error_field(&err)`, the log shows `error=… error.sources=[…]`.
#[must_use]
pub(crate) fn error_field<'a>(error: &'a (dyn std::error::Error + 'static)) -> &'a (dyn std::error::Error + 'static) {
    error
}
