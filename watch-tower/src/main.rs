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

use tracing::{debug, error, info, trace};
use watch_tower_cli::{self as cli, CliError, Command};
use watch_tower_config::AppConfig;

fn process_command_line_args() -> Result<(), CliError> {
    trace!("Processing command-line arguments");
    let command = cli::parse(std::env::args_os())?;
    debug!(?command, "Running command");
    match command {
        Command::Open { files } => {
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
