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

use crate::window::{open_standalone, open_window};
use std::path::PathBuf;
use tracing::{error, info};
use watch_tower_config::{error_field, finish_logging};
use watch_tower_ipc::scope::Scope;
use watch_tower_ipc::server::{self, Bind, Endpoint};
use watch_tower_ui::Mode;

/// Runs this process as the server. Its own files, if it has any, take the
/// same way as those of clients.
pub fn run_server(endpoint: Endpoint, own: Option<(Vec<PathBuf>, bool)>) {
    match endpoint.start() {
        Ok((server, requests)) => {
            if let Some((files, new_window)) = own {
                server.open_own_files(files, new_window);
            }

            open_window(Mode::Server(server, requests));
        }
        Err(err) => {
            let files = own.map_or_default(|(files, _)| files);
            open_standalone(
                files,
                false,
                &format!(
                    "couldn't serve the endpoint: {}",
                    snafu::Report::from_error(&err)
                ),
            );
        }
    }
}

/// `--role server`: started by a client that found no server. If another process
/// got there first, this one ends before it loads anything.
pub fn serve(scope: &Scope) {
    match server::bind(scope) {
        Ok(Bind::Bound(endpoint)) => run_server(*endpoint, None),
        Ok(Bind::AlreadyRunning) => info!("Another server is already running; ending"),
        Err(err) => {
            error!(error = error_field(&err), "Couldn't create the endpoint");
            eprintln!("Watch Tower couldn't create its endpoint: {err}");
            finish_logging();
            std::process::exit(1);
        }
    }
}
