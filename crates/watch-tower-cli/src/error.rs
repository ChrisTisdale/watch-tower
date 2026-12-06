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

//! Why the command line couldn't be used.

use snafu::Snafu;

/// Why the command line couldn't be parsed or a completion script couldn't be written.
#[derive(Debug, Snafu)]
#[non_exhaustive]
#[snafu(visibility(pub(crate)))]
pub enum CliError {
    /// The command line couldn't be parsed, or asked for help or the version.
    #[snafu(display("Failed to parse command line arguments"))]
    Parse {
        /// The parser's error, which prints its own message.
        source: clap::Error,
    },
    /// The output file for the completion script couldn't be created.
    #[snafu(display("Failed to create output file {path}"))]
    CreateOutput {
        /// The file that couldn't be created.
        path: String,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The shell named on the command line isn't supported.
    #[snafu(display("Invalid or unknown shell.  Please specify a valid shell."))]
    InvalidShell,
    /// The completion script couldn't be written.
    #[snafu(display("Failed to generate completions"))]
    WriteCompletions {
        /// The underlying I/O error.
        source: std::io::Error,
    },
}
