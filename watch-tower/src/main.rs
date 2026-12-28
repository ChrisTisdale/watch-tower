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

//! The `watch-tower` executable: parses the command line, then hands the files
//! to the running Watch Tower, becomes it, or opens a window of its own; or
//! writes a completion script.
//!
//! - **From a terminal**, a launch is a client: it connects to the running
//!   process, starting one in the background if there is none, sends the files
//!   and returns once they are open.
//! - **From a desktop, Explorer or Finder**, a launch first tries to become the
//!   running process itself, since desktops may track the process they start.
//! - **If the running process can't be used**, the launch opens the files in a
//!   window of its own, so a file is never dropped.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod command;
mod current_scope;
mod exit;
mod folders;
mod hand_on;
mod logging;
mod panic_hook;
mod serve;
mod window;

use tracing::{debug, error};
use watch_tower_cli::CliError;
use watch_tower_config::{error_field, finish_logging};

#[snafu::report]
fn main() -> Result<(), CliError> {
    let _logging = logging::start_logging();
    match command::run() {
        Ok(()) => Ok(()),
        Err(CliError::Parse { source }) => {
            debug!(kind = %source.kind(), "Exiting with the command line's help or error");
            finish_logging();
            source.exit()
        }
        Err(e) => {
            error!(error = error_field(&e), "Watch Tower stopped with an error");
            Err(e)
        }
    }
}
