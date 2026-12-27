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

use crate::panic_hook;
use std::sync::OnceLock;
use tracing::{error, warn};
use watch_tower_config::{AppConfig, LoggingConfig, LoggingError, error_field, finish_logging};

static STARTUP_LOGGING: OnceLock<LoggingConfig> = OnceLock::new();

/// Finishes logging when `main` returns. Exiting the process and aborting on a
/// panic don't drop it, so those call [`finish_logging`] themselves.
#[must_use]
pub struct LoggingGuard;

impl Drop for LoggingGuard {
    fn drop(&mut self) {
        finish_logging();
    }
}

pub fn start_logging() -> LoggingGuard {
    let logging = AppConfig::load_logging_config();
    let directories = watch_tower_directories::app_dirs();
    match logging.setup_logger(directories.as_ref().ok().copied()) {
        Ok(()) => {}
        Err(
            err @ (LoggingError::SetGlobalDefault { .. }
            | LoggingError::SetLogger { .. }
            | LoggingError::AlreadyInitialized),
        ) => {
            // No logger exists to record this, so report it on stderr.
            eprintln!(
                "Warning: diagnostic logging is unavailable: {}",
                snafu::Report::from_error(err)
            );
        }
        Err(err) => warn!(
            error = error_field(&err),
            "Can't open the log file; logging to stderr"
        ),
    }

    let _ = STARTUP_LOGGING.set(logging);
    panic_hook::install();
    if let Err(err) = directories {
        error!(
            error = error_field(&err),
            "Can't find the application's folders; settings and session state won't be saved"
        );
    }

    LoggingGuard
}

pub fn startup_logging() -> Option<&'static LoggingConfig> {
    STARTUP_LOGGING.get()
}
