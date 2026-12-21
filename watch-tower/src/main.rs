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

use std::path::PathBuf;
use tracing::{debug, error, info, trace, warn};
use watch_tower_cli::{self as cli, CliError, Command, Role};
use watch_tower_config::AppConfig;
use watch_tower_ipc::client::{self, OpenFiles, OpenHere, Opened};
use watch_tower_ipc::scope::{self, Scope};
use watch_tower_ipc::server::{self, Bind, Endpoint};
use watch_tower_platform::{ipc, launch};
use watch_tower_ui::Mode;

/// Loads the configuration, sets up logging and runs the application until it
/// quits. `warning` is what made this process open a window of its own.
fn open_window(mode: Mode, warning: Option<String>) {
    info!("Loading application configuration for open command");
    let config = AppConfig::load_config_or_default();
    if let Err(err) = config.setup_logging() {
        // No logger may exist to record this, so report it on stderr.
        eprintln!(
            "Warning: diagnostic logging is unavailable: {}",
            snafu::Report::from_error(err)
        );
    }
    if let Some(warning) = warning {
        warn!(%warning, "Opening a window of its own");
    }
    watch_tower_ui::run(config, mode);
}

/// Opens `files` in a window that no client finds. From a terminal that
/// is a detached child, so the terminal is free again; with `--wait` and from
/// a desktop it is this process, so that waiting still works.
fn open_standalone(files: Vec<PathBuf>, detach: bool, warning: Option<String>) {
    if detach {
        match launch::spawn_detached(cli::standalone_args(&files)) {
            Ok(()) => return,
            Err(err) => eprintln!("Warning: couldn't detach from the terminal: {err}"),
        }
    }
    open_window(Mode::Standalone(files), warning);
}

/// Runs this process as the server. Its own files, if it has any, take the
/// same way as those of clients.
fn run_server(endpoint: Endpoint, own: Option<(Vec<PathBuf>, bool)>) {
    match endpoint.start() {
        Ok((server, requests)) => {
            if let Some((files, new_window)) = own {
                server.open_own_files(files, new_window);
            }
            open_window(Mode::Server(server, requests), None);
        }
        Err(err) => {
            let files = own.map_or_default(|(files, _)| files);
            open_standalone(
                files,
                false,
                Some(format!("couldn't serve the endpoint: {err}")),
            );
        }
    }
}

/// `--role server`: started by a client that found no server. If another process
/// got there first, this one ends before it loads anything.
fn serve(scope: &Scope) {
    match server::bind(scope) {
        Ok(Bind::Bound(endpoint)) => run_server(*endpoint, None),
        Ok(Bind::AlreadyRunning) => debug!("Another server is already running"),
        Err(err) => {
            eprintln!("Watch Tower couldn't create its endpoint: {err}");
            std::process::exit(1);
        }
    }
}

fn current_scope() -> Result<Scope, String> {
    watch_tower_config::app_dirs()
        .map(|dirs| scope::current(&dirs.config_dir))
        .map_err(|err| err.to_string())
}

/// The token that lets the server bring its window to the front on Wayland,
/// which the launcher of this process passed in its environment.
fn activation_token() -> Option<String> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
}

/// Sends `files` to the server, or becomes it, or opens a window of its own.
fn hand_on(files: Vec<PathBuf>, role: Role, new_window: bool, connected: bool) {
    let wait_until_closed = role == Role::WaitingClient;
    let from_desktop = role == Role::Desktop || (role == Role::Client && !connected);
    // From a terminal, a window of its own is a detached child.
    let detach = role == Role::Client && connected;
    let scope = match current_scope() {
        Ok(scope) => scope,
        Err(err) => {
            open_standalone(files, detach, Some(format!("no scope: {err}")));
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
                    Some(format!("couldn't create the endpoint: {err}")),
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
    let mut start_server = || launch::spawn_detached(cli::server_args());
    match client::open_in_server(&scope, &request, &mut start_server) {
        Ok(Opened::Done) => info!("The server opened the files"),
        Ok(Opened::Waiting(waiting)) => {
            if let Err(err) = waiting.wait() {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        Err(OpenHere::CantStartServer(err)) if wait_until_closed => {
            open_standalone(
                request.paths,
                false,
                Some(format!("couldn't start Watch Tower: {err}")),
            );
        }
        Err(OpenHere::CantStartServer(err)) => {
            debug!(error = %err, "Couldn't start a server; becoming it");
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
                    Some(format!("couldn't start Watch Tower: {err}")),
                ),
            }
        }
        Err(open_here) => {
            let warning = open_here.warning();
            eprintln!("Warning: {warning}");
            open_standalone(request.paths, detach, Some(warning));
        }
    }
}

fn process_command_line_args() -> Result<(), CliError> {
    trace!("Processing command-line arguments");
    let command = cli::parse(std::env::args_os());
    let background = matches!(
        command,
        Ok(Command::Open {
            role: Role::Server | Role::Standalone,
            ..
        })
    );
    // Before anything is printed, including the parser's errors.
    let connected = !background && launch::connect();
    let command = command?;
    debug!(?command, "Running command");
    match command {
        Command::Open {
            files,
            role: Role::Standalone,
            ..
        } => {
            open_window(Mode::Standalone(files), None);
        }
        Command::Open {
            role: Role::Server, ..
        } => match current_scope() {
            Ok(scope) => serve(&scope),
            Err(err) => {
                eprintln!("Watch Tower couldn't find its directories: {err}");
                std::process::exit(1);
            }
        },
        Command::Open {
            files,
            role,
            new_window,
        } => {
            if !ipc::has_display() {
                eprintln!("Watch Tower needs a display: neither WAYLAND_DISPLAY nor DISPLAY is set");
                std::process::exit(1);
            }
            hand_on(files, role, new_window, connected);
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
