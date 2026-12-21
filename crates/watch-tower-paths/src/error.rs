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

use snafu::Snafu;
use std::path::PathBuf;

/// Why a path couldn't be resolved.
#[derive(Debug, Snafu)]
#[non_exhaustive]
#[snafu(visibility(pub(crate)))]
pub enum ResolveError {
    /// The path couldn't be made absolute.
    #[snafu(display("Unable to canonicalize path {}", path.display()))]
    Canonicalize {
        /// The path.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The home directory, needed to expand `~`, couldn't be found.
    #[snafu(display("Unable to find the home directory for {}", path.display()))]
    HomeDirectory {
        /// The path being resolved.
        path: PathBuf,
    },
    /// The prefix couldn't be removed from the path.
    #[snafu(display("Unable to strip prefix {prefix} from {}", path.display()))]
    StripPrefix {
        /// The prefix.
        prefix: String,
        /// The path.
        path: PathBuf,
        /// The underlying error.
        source: std::path::StripPrefixError,
    },
}

impl ResolveError {
    /// Whether the path doesn't exist, as opposed to existing but being
    /// unusable.
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Canonicalize { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
    }
}
