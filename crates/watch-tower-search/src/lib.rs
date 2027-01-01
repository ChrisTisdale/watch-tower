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

//! Searching a file for lines that match a pattern, without the UI.
//!
//! A search streams the file from disk, apart from the display cache, and
//! can resume where an earlier one stopped, so following a growing file
//! searches only the new lines.

pub mod line_matcher;
mod searcher;
pub mod shared_limit;

pub use grep::{matcher::Matcher, regex::RegexMatcher};
pub use searcher::{
    MAX_SEARCH_RESULTS, MAX_SEARCHED_LINE_BYTES, SearchError, SearchMatch, SearchProgress, SearchStart, build_matcher,
    search_file_from,
};
pub use shared_limit::{MAX_MATCH_TEXT_BYTES, matches_per_file, share_match_text};
