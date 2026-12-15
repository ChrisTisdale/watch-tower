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

//! The `watch-tower` executable: parses the command line, then opens the
//! window or writes a completion script.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;
use tracing::{debug, error, info, trace};
use watch_tower_cli::{self as cli, CliError, Command, Launch};
use watch_tower_config::AppConfig;
use watch_tower_platform::launch;

/// Opens `files` in a process of its own. Returns whether it started.
fn open_detached(files: &[PathBuf]) -> bool {
    match launch::spawn_detached(cli::detached_args(files)) {
        Ok(()) => true,
        Err(err) => {
            eprintln!("Warning: couldn't detach from the terminal: {err}");
            false
        }
    }
}

fn open_window(files: Vec<PathBuf>) {
    info!("Loading application configuration for open command");
    let config = AppConfig::load_config_or_default();
    if let Err(err) = config.setup_logging() {
        // No logger may exist to record this, so report it on stderr.
        eprintln!(
            "Warning: diagnostic logging is unavailable: {}",
            snafu::Report::from_error(err)
        );
    }
    watch_tower_ui::run(config, files);
}

fn process_command_line_args() -> Result<(), CliError> {
    trace!("Processing command-line arguments");
    let command = cli::parse(std::env::args_os());
    let detached = matches!(
        command,
        Ok(Command::Open {
            launch: Launch::Detached,
            ..
        })
    );
    // Before anything is printed, including the parser's errors.
    let connected = !detached && launch::connect();
    let command = command?;
    debug!(?command, "Running command");
    match command {
        Command::Open { files, launch } => {
            let detach = connected && launch == Launch::Detach;
            if !(detach && open_detached(&files)) {
                open_window(files);
            }
        }
        Command::Completions { shell, output } => cli::completions::write(shell, output.as_deref())?,
    }

    info!("Successfully processed command-line arguments");
    Ok(())
}

#[snafu::report]
fn main() -> Result<(), CliError> {
    match process_command_line_args() {
        Ok(()) => Ok(()),
        Err(CliError::Parse { source }) => source.exit(),
        Err(e) => {
            error!(error = ?e, "Application terminated with unhandled error");
            Err(e)
        }
    }
}
