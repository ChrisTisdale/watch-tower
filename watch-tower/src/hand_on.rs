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

use crate::current_scope::current_scope;
use crate::serve::run_server;
use crate::window::open_standalone;
use std::path::PathBuf;
use tracing::{debug, error, info};
use watch_tower_cli::{self as cli, Role};
use watch_tower_config::error_field;
use watch_tower_ipc::client::{self, OpenFiles, OpenHere};
use watch_tower_ipc::server::{self, Bind};
use watch_tower_platform::launch;

/// The token that lets the server bring its window to the front on Wayland,
/// which the launcher of this process passed in its environment.
fn activation_token() -> Option<String> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
}

/// Sends `files` to the server, or becomes it, or opens a window of its own.
pub fn hand_on(files: Vec<PathBuf>, role: Role, new_window: bool, connected: bool) {
    let wait_until_closed = role == Role::WaitingClient;
    let from_desktop = role == Role::Desktop || (role == Role::Client && !connected);
    // From a terminal, a window of its own is a detached child.
    let detach = role == Role::Client && connected;
    debug!(from_desktop, connected, "Handing the files on");
    let scope = match current_scope() {
        Ok(scope) => scope,
        Err(err) => {
            open_standalone(files, detach, &format!("no scope: {err}"));
            return;
        }
    };

    if from_desktop {
        match server::bind(&scope) {
            Ok(Bind::Bound(endpoint)) => {
                run_server(*endpoint, Some((files, new_window)));
                return;
            }
            Ok(Bind::AlreadyRunning) => {}
            Err(err) => {
                open_standalone(
                    files,
                    false,
                    &format!(
                        "couldn't create the endpoint: {}",
                        snafu::Report::from_error(&err)
                    ),
                );

                return;
            }
        }
    }

    let request = OpenFiles {
        paths: files,
        new_window,
        wait_until_closed,
        activation_token: activation_token(),
    };

    debug!(
        activation_token = request.activation_token.is_some(),
        "Sending the files to the running Watch Tower"
    );

    let mut start_server = || launch::spawn_detached(cli::server_args());
    match client::open_in_server(&scope, &request, &mut start_server) {
        Ok(client::Opened::Done) => {}
        Ok(client::Opened::Waiting(waiting)) => {
            debug!("Waiting for the files' tabs to close");
            if let Err(err) = waiting.wait() {
                error!(error = error_field(&err), "Stopped waiting for the files");
                eprintln!("{err}");
                watch_tower_config::finish_logging();
                std::process::exit(1);
            }

            info!("The files' tabs closed");
        }
        Err(OpenHere::CantStartServer(err)) if wait_until_closed => {
            open_standalone(
                request.paths,
                false,
                &format!("couldn't start Watch Tower: {err}"),
            );
        }
        Err(OpenHere::CantStartServer(err)) => {
            debug!(
                error = error_field(&err),
                "Couldn't start a server; becoming it"
            );

            if detach {
                eprintln!(
                    "Warning: couldn't start Watch Tower in the background ({err}); it runs in this terminal until it quits"
                );
            }

            match server::bind(&scope) {
                Ok(Bind::Bound(endpoint)) => run_server(*endpoint, Some((request.paths, new_window))),
                _ => open_standalone(
                    request.paths,
                    false,
                    &format!("couldn't start Watch Tower: {err}"),
                ),
            }
        }
        Err(open_here) => {
            let warning = open_here.warning();
            eprintln!("Warning: {warning}");
            open_standalone(request.paths, detach, &warning);
        }
    }
}
