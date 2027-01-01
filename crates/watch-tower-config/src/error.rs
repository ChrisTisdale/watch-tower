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

use crate::ResolveError;
use snafu::Snafu;
use std::fmt::Display;
use std::path::PathBuf;

/// A configuration value that isn't one of the accepted values, such as an
/// unknown log level. Only ever shown as a message.
#[derive(Debug, Snafu)]
#[snafu(display("invalid {kind}: {value} (expected {expected})"))]
pub struct InvalidValue {
    kind: &'static str,
    value: String,
    expected: &'static str,
}

impl InvalidValue {
    /// An error for `value`, which isn't a valid `kind`; `expected` lists the
    /// accepted values.
    #[must_use]
    pub fn new(kind: &'static str, value: impl Display, expected: &'static str) -> Self {
        Self {
            kind,
            value: value.to_string(),
            expected,
        }
    }
}

/// Why the configuration couldn't be loaded or saved.
#[derive(Debug, Snafu)]
#[non_exhaustive]
#[snafu(visibility(pub(crate)))]
pub enum ConfigError {
    /// The file couldn't be read.
    #[snafu(display("Failed to read file {}", path.display()))]
    Read {
        /// The file.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The file isn't valid TOML or doesn't match the configuration schema.
    #[snafu(display("Failed to parse TOML file {}", path.display()))]
    Parse {
        /// The file.
        path: PathBuf,
        /// The TOML error.
        #[snafu(source(from(toml::de::Error, Box::new)))]
        source: Box<toml::de::Error>,
    },
    /// The home directory couldn't be found.
    #[snafu(display("Unable to find home directory"))]
    HomeDirectory,
    /// A path in the configuration couldn't be resolved.
    #[snafu(display("Failed to resolve the path {}", path.display()))]
    Resolve {
        /// The path.
        path: PathBuf,
        /// Why it couldn't be resolved.
        source: ResolveError,
    },
    /// The configuration couldn't be written as TOML.
    #[snafu(display("Failed to serialize the configuration as TOML"))]
    Serialize {
        /// The TOML error.
        source: toml::ser::Error,
    },
    /// The file couldn't be read at startup and has no backup, so it isn't
    /// replaced.
    #[snafu(display(
        "{} couldn't be read or backed up, so it wasn't replaced. Fix or move the file, then restart",
        path.display()
    ))]
    NotBackedUp {
        /// The file.
        path: PathBuf,
    },
    /// The file couldn't be written.
    #[snafu(display("Failed to write {}", path.display()))]
    Write {
        /// The file.
        path: PathBuf,
        /// The underlying I/O error.
        source: std::io::Error,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_value_names_the_accepted_values() {
        let error = InvalidValue::new("log level", "loud", "off or error");
        assert_eq!(
            error.to_string(),
            "invalid log level: loud (expected off or error)"
        );
    }
}
