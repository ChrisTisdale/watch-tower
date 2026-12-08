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
use tracing::dispatcher::SetGlobalDefaultError;

/// Why diagnostic logging couldn't be set up or changed.
#[derive(Debug, Snafu)]
#[non_exhaustive]
#[snafu(visibility(pub))]
pub enum LoggingError {
    /// The global tracing subscriber couldn't be set.
    #[snafu(display("Error setting global default logger"))]
    SetGlobalDefault {
        /// The underlying error.
        source: SetGlobalDefaultError,
    },
    /// The `log` crate's logger couldn't be set.
    #[snafu(display("Error setting logger"))]
    SetLogger {
        /// The underlying error.
        source: tracing_log::log::SetLoggerError,
    },
    /// The folder for log files couldn't be determined.
    #[snafu(display("Unable to find the log folder"))]
    NoLogDirectory,
    /// A relative log folder couldn't be resolved against the working directory.
    #[snafu(display("Unable to resolve the log folder {}: {source}", path.display()))]
    ResolveLogDirectory {
        /// The log folder.
        path: std::path::PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The log folder couldn't be created.
    #[snafu(display("Unable to create the log folder {}: {source}", path.display()))]
    CreateLogDirectory {
        /// The log folder.
        path: std::path::PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The log file in an existing folder couldn't be opened.
    #[snafu(display("Unable to open a log file in {}: {source}", path.display()))]
    CreateAppender {
        /// The log folder.
        path: std::path::PathBuf,
        /// The underlying error.
        source: tracing_appender::rolling::InitError,
    },
    /// Logging was already set up.
    #[snafu(display("Logging is already initialized"))]
    AlreadyInitialized,
    /// Logging hasn't been set up yet.
    #[snafu(display("Logging is not initialized"))]
    NotInitialized,
    /// The new logging settings couldn't be applied.
    #[snafu(display("Unable to apply the new logging settings"))]
    ReloadFailed,
}
